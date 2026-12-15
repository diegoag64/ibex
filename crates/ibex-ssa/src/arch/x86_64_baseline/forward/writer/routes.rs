//! @ref LLP 0032.002#2.4 — stage writers selected by argument type.
use super::*;
use ibex_bc::spec::{
    TYPEOF_TAG_BOOLEAN, TYPEOF_TAG_FUNCTION, TYPEOF_TAG_NEGATE, TYPEOF_TAG_NUMBER,
    TYPEOF_TAG_STRING,
};
use ibex_value::HeapPtr32;

#[derive(Clone, Copy, Debug)]
enum Kind {
    Integer,
    OtherNumber,
    String,
    Boolean(bool),
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Route(u8, Kind);

pub(super) fn select(meta: &FunctionMeta, code: &[DecodedInst]) -> Option<Vec<Option<Route>>> {
    if code.len() > 96
        || meta.code_len > 512
        || !code.iter().any(|d| matches!(d.op, Op::CallProp1 { .. }))
    {
        return None;
    }
    let src = code.iter().find_map(|d| match d.op {
        Op::JTypeOf { src, tag, .. }
            if u16::from(src) < meta.num_params
                && matches!(
                    tag & !TYPEOF_TAG_NEGATE,
                    TYPEOF_TAG_BOOLEAN | TYPEOF_TAG_STRING | TYPEOF_TAG_NUMBER
                ) =>
        {
            Some(src)
        }
        _ => None,
    })?;
    if std::env::var_os("IBEX_JIT_NO_WRITER_ROUTES").is_some() {
        return None;
    }
    Some(
        [
            Kind::Integer,
            Kind::OtherNumber,
            Kind::String,
            Kind::Boolean(true),
            Kind::Boolean(false),
        ]
        .into_iter()
        .map(|kind| Some(Route(src, kind)))
        .collect(),
    )
}

impl Route {
    pub(super) fn matches(self, input: Input) -> bool {
        memory(input) == Some((REGS, offset(self.0)))
    }

    // These are implications of guard(), valid only on the same input.
    pub(super) fn safe_integer(self) -> Option<bool> {
        match self.1 {
            Kind::Integer => Some(true),
            Kind::OtherNumber => Some(false),
            _ => None,
        }
    }

    pub(super) fn branch(self, tag: u8) -> Option<bool> {
        let kind = match self.1 {
            Kind::Integer | Kind::OtherNumber => TYPEOF_TAG_NUMBER,
            Kind::Boolean(_) => TYPEOF_TAG_BOOLEAN,
            Kind::String => TYPEOF_TAG_STRING,
        };
        let test = tag & !TYPEOF_TAG_NEGATE;
        if test > TYPEOF_TAG_FUNCTION {
            return None;
        }
        Some((kind == test) != (tag & TYPEOF_TAG_NEGATE != 0))
    }

    pub(super) fn guard(self, a: &mut X64Asm<'_>, next: Label) {
        a.mov_rm64(SCR0, REGS, offset(self.0));
        match self.1 {
            Kind::Integer | Kind::OtherNumber => {
                a.mov_ri64(SCR1, VAL_FIRST_TAG_BITS);
                a.cmp_rr(SCR0, SCR1);
                a.jcc(Cc::Ae, next);
                a.movq_xmm_gpr(F_SCR0, SCR0);
                a.cvttsd2si_r64(SCR1, F_SCR0);
                // An exact i32 round trip proves a safe integer. Failure
                // of the i64 round trip proves the opposite. Leave NaN and
                // larger exact integers to dispatch, including 2^32 + 1.
                if matches!(self.1, Kind::Integer) {
                    a.cvtsi2sd_r32(F_SCR1, SCR1);
                    a.ucomisd(F_SCR0, F_SCR1);
                    a.jcc(Cc::P, next);
                    a.jcc(Cc::Ne, next);
                } else {
                    a.cvtsi2sd_r64(F_SCR1, SCR1);
                    a.ucomisd(F_SCR0, F_SCR1);
                    a.jcc(Cc::E, next);
                }
            }
            Kind::String => {
                a.mov_ri64(SCR1, VAL_PTAG_MASK);
                a.and_rr(SCR0, SCR1);
                a.mov_ri64(SCR1, VAL_PTAG_STRING);
                a.cmp_rr(SCR0, SCR1);
                a.jcc(Cc::Ne, next);
            }
            Kind::Boolean(value) => {
                a.mov_ri64(SCR1, Value::from_bool(value).0);
                a.cmp_rr(SCR0, SCR1);
                a.jcc(Cc::Ne, next);
            }
        }
    }
}

impl Writer<'_, '_> {
    pub(super) fn boolean(&mut self, input: Input) -> Option<bool> {
        if let Input::Literal(v) = input {
            return if v == Value::TRUE {
                Some(true)
            } else if v == Value::FALSE {
                Some(false)
            } else {
                None
            };
        }
        if let Some(route) = self.route
            && route.matches(input)
            && let Kind::Boolean(value) = route.1
        {
            return Some(value);
        }
        let a = &mut self.t.a;
        input.load(a, SCR0)?;
        a.mov_ri64(SCR1, VAL_ETAG_FALSE);
        a.cmp_rr(SCR0, SCR1);
        a.jcc(Cc::Ne, self.cold);
        Some(false)
    }

    // The pending number is written to a checked fixed DataView. A later
    // data lookup can observe neither it nor the pending cursor through
    // this distinct ordinary receiver or through the view's own fields.
    pub(super) fn later_read(&self, object: Input, atom: u16) -> Option<()> {
        if self.route.is_none() || self.copy || self.second.is_some() {
            return None;
        }
        let store = self.store?;
        let vm = self.t.vm;
        let view = self.checked_view?;
        if memory(self.view?.1)? != view || store.shape == vm.state.dataview_shape_id {
            return None;
        }
        if receiver(object) {
            let key = *vm
                .modules
                .get(self.t.module as usize)?
                .mod_str_atoms
                .get(atom as usize)?;
            if key == u32::MAX || vm.shapes.lookup(store.shape, key).is_some() {
                return None;
            }
        } else if memory(object)? != view {
            return None;
        }
        Some(())
    }
}

pub(in super::super::super) fn sample_closure(vm: &Vm, hint: Option<IcHint>, holder: u32) -> Option<Value> {
    let IcHint::ProtoJsMethod {
        holder_slot,
        holder_is_overflow,
        ..
    } = hint?
    else {
        return None;
    };
    let ptr = HeapPtr32::new(holder);
    // SAFETY: classify_live_pic verified this live holder and slot.
    let cap = unsafe { (*vm.heap.ptr_to_raw(ptr).cast::<ibex_heap::CellHeader>()).aux() };
    let slot = u32::from(holder_slot)
        + if holder_is_overflow {
            u32::from(cap)
        } else {
            0
        };
    Some(ibex_vm::object::read_own_slot(vm, ptr, slot))
}

// An unsupported arm can have emitted partial code and new labels.
// It has not bound any label belonging to an earlier arm.
pub(super) struct Checkpoint(usize, usize, usize, usize);
impl Checkpoint {
    pub(super) fn new(b: &CodeBuf) -> Self {
        Self(b.hot.len(), b.far.len(), b.labels.len(), b.fixups.len())
    }
    pub(super) fn discard(self, b: &mut CodeBuf) {
        b.truncate_hot(self.0);
        b.far.truncate(self.1);
        b.labels.truncate(self.2);
        b.fixups.truncate(self.3);
        b.set_section(Section::Hot);
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::super::tests::run_mode;
    use super::*;

    const ROUTES: &str = r#"
    (function(){
        "use strict";
        class Stream {
            constructor() {
                this.cursor = 0;
                this.data = new DataView(new ArrayBuffer(512));
                this.limit = 3;
                this.force = false;
            }
            check(n) {
                if (this.data.byteLength < this.cursor + n) throw "full";
            }
            byte(n) {
                this.check(1);
                this.data.setUint8(this.cursor,n);
                this.cursor++;
            }
            real(n) {
                this.check(8);
                this.data.setFloat64(this.cursor,n);
                this.cursor += 8;
            }
            decimal(n) {
                this.byte(238);
                this.real(n);
            }
            number(n) {
                if (!this.force && Number.isSafeInteger(n)) {
                    if (n >= 0) {
                        if (n < 128) this.byte(n);
                        else this.decimal(n);
                    } else this.byte(254);
                } else this.decimal(n);
            }
            bit(b) {
                if (b === false) this.byte(25);
                else this.byte(26);
            }
            write(v, depth) {
                if (depth > this.limit) throw "deep";
                if(v==null) this.byte(7);
                else if(typeof v === "boolean") this.bit(v);
                else if(typeof v === "number") {
                    if(!this.force) this.number(v);
                    else this.decimal(v);
                } else if(typeof v === "string") this.byte(8);
                else this.byte(0);
            }
        }
        const w = new Stream(), raw = new Uint8Array(w.data.buffer);

        w.write(1.25, 1);
        w.write(2, 1);
        w.write(false, 1);
        for (let i=0; i<10; i++) {
            w.write(i+0.125, 3);
            w.write(i, 2);
            w.write(false, 1);
        }
    "#;

    fn compare(tail: &str) {
        let src = format!("{ROUTES}{tail}\nprint(w.cursor,raw.subarray(0,160).join(',')); }})();");
        for step in [u64::MAX, 1, 7, 23] {
            let expected = run_mode(&src, step, false, false, |_| false);
            for stress in [true, false] {
                let got = run_mode(&src, step, true, stress, |op| {
                    matches!(op, Op::JTypeOf { .. })
                });
                assert_eq!(got, expected);
            }
        }
    }

    #[test]
    fn typed_calls_guard_primitive_values_and_live_predicates() {
        compare(
            r#"
            w.write("abc",1);
            w.write(true,1);
            w.write(null,1);
            w.write(-0,1);
            w.write(-2,1);
            w.write(128,1);
            w.write(2**32+1,1);
            w.write(NaN,1);
            w.write(Infinity,1);
            try {w.write(1,4);} catch(e) {print(e);}
            Number.isSafeInteger = function(n) {print("test",n); return false;};
            w.write(17,1);
        "#,
        );
    }

    fn writer_state(src: &str) -> (bool, bool, u8, u16) {
        use crate::driver_jit::install_runtime_jit;
        use ibex_vm::{VmConfig, jit_rt::PRIMITIVE_WRITER};

        let bc = ibex_compile::compile_source(src, &Default::default()).unwrap();
        let mut vm = Vm::new(VmConfig::default()).unwrap();
        install_runtime_jit(&mut vm, Default::default(), 4);
        vm.run_module(bc).unwrap();
        let m = &vm.modules[0];
        let id = m.func_metas.iter().position(|meta| {
            m.view().string_to_rust(meta.name_str).as_deref() == Some("write")
        }).unwrap();
        (m.jit_fns[id].is_some(), m.funcs[id].pad0 == PRIMITIVE_WRITER,
         m.jit_evictions[id], m.jit_hotness[id])
    }

    #[test]
    fn primitive_writer_marker_requires_a_guard_on_argument_zero() {
        let first = format!("{ROUTES}}})();");
        let second = first
            .replace("write(v, depth)", "write(depth, v)")
            .replace("w.write(", "send(")
            .replace("const w =", "function send(v,d){ w.write(d,v); } const w =");
        let enabled = std::env::var_os("IBEX_JIT_NO_WRITER_ENTRY").is_none();
        assert_eq!(writer_state(&first), (true, enabled, 0, u16::MAX));
        assert_eq!(writer_state(&second), (true, false, 0, u16::MAX));
    }

    #[test]
    fn evicted_writer_counts_object_calls_toward_recompilation() {
        let misses = "w.write({},1,2);".repeat(9);
        let objects = "w.write({},1);".repeat(3);
        let (compiled, _, evictions, remaining) =
            writer_state(&format!("{ROUTES}{misses}{objects}}})();"));
        assert!(!compiled);
        assert_eq!((evictions, remaining), (1, 5));
    }

    #[test]
    fn object_arguments_preserve_writer_entry_and_call_order() {
        compare(
            r#"
            const object = {};
            w.write(object,1);
            w.write([],1);
            w.write(object);
            w.write(object,1,2);
            let hits = 0;
            Object.defineProperty(w,"limit",{get(){
                ++hits;
                if (hits === 2) throw 71;
                return 3;
            }});
            w.write([],1);
            try { w.write(object,1); } catch (e) { print(e,w.cursor); }
            w.write(42,1);
            print(hits);
        "#,
        );
    }

    #[test]
    fn two_staged_writes_resume_before_a_late_throw_or_getter() {
        compare(
            r#"
            w.data = new DataView(raw.buffer,0,w.cursor+2);
            try { w.write(1.25,1); } catch(e) {print(e,w.cursor,raw[w.cursor-1]);}
            w.data = new DataView(raw.buffer);
            Object.defineProperty(Stream.prototype,"real",{get(){
                print(w.cursor,raw[w.cursor-1]);
                throw 71;
            }});
            try { w.write(2.5,1); } catch(e) {print(e);}
        "#,
        );
    }

    #[test]
    fn prototype_slot_replacements_remain_visible() {
        compare(
            r#"
            Stream.prototype.byte = function(v){print("new", v, this.cursor);};
            w.write(1,1);
            w.write(1.25,1);
            w.write(false,1);
            Object.defineProperty(w,"number",{get(){ print("lookup"); throw 42; }});
            try {w.write(1,1);} catch(e) {print(e);}
        "#,
        );
    }
}
