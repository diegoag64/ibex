use super::*;
use crate::regexp_exec::Trial;

#[test]
fn string_match_observes_symbol_flags_and_exec_in_order() {
    let bytes = ibex_compile::compile_source(
        r#"
        const rx = /x/;
        const p = RegExp.prototype;
        const match = Object.getOwnPropertyDescriptor(p, Symbol.match);
        const flags = Object.getOwnPropertyDescriptor(p, "flags");
        const exec = Object.getOwnPropertyDescriptor(p, "exec");
        function check() { return "x".match(rx); }
        for (let i = 0; i < 20; i++) if (check()[0] !== "x") throw "warm";
        let order = "";
        Object.defineProperty(p, "exec", { configurable: true, get() {
            order += "e";
            return exec.value;
        }});
        Object.defineProperty(p, Symbol.match, { configurable: true, get() {
            order += "m";
            return function (s) { return this === rx && s === "x" ? 123 : 0; };
        }});
        if (check() !== 123 || order !== "m") throw "match";
        Object.defineProperty(p, Symbol.match, match);
        Object.defineProperty(p, "flags", { configurable: true, get() {
            order += "f";
            return "";
        }});
        if (check()[0] !== "x" || order !== "mfe") throw "flags";
        Object.defineProperty(p, "flags", flags);
        Object.defineProperty(p, "exec", exec);
        if (check()[0] !== "x" || order !== "mfe") throw "restore";
        Object.defineProperty(rx, Symbol.match, { get() { throw 456; } });
        try { check(); throw "missed"; } catch (err) { if (err !== 456) throw err; }
        globalThis.ok = 1;
        "#,
        &Default::default(),
    )
    .unwrap();
    for fuel_budget in [u64::MAX, 100_000] {
        let mut vm = crate::Vm::new(crate::VmConfig {
            lockdown: false,
            fuel_budget,
            ..Default::default()
        })
        .unwrap();
        vm.run_module(bytes.clone()).unwrap();
        assert_eq!(vm.get_global("ok").as_f64(), Some(1.0));
    }
}

// @ref LLP 0001#3.4 — a literal can feed a cached lookup, a getter or a throw.
#[test]
fn literal_reads_resume_at_mutated_prototypes() {
    use crate::{RunOutcome, Vm, VmConfig};

    let src = r#"
        function probe(value) { return /abc/g.exec(value); }
        function text(key) { return "cab".replace(key, "!"); }
        function last() { return /abc/g.lastIndex; }
        function make() { return /abc/g; }
        function missing() { return /abc/g.unset; }
        var count = 0, calls = 0, saw = 0;
        for (var i = 0; i < 40; ++i) {
            if (probe("zabc").index !== 1 || text("a") !== "c!b" || last() !== 0 || missing() !== undefined) throw 1;
            var a = make(), b = make();
            a.lastIndex = 5;
            if (a === b || b.lastIndex !== 0) throw 2;
        }
        var original = String.prototype.replace;
        Object.defineProperty(String.prototype, "replace", { configurable:true, get() {
            count++;
            if (count === 2) throw 77;
            return function(k, v) { return this + k + v; };
        }});
        if (text("a") !== "caba!") throw 3;
        try { text("a"); throw 4; } catch (e) { if (e !== 77) throw e; }
        Object.defineProperty(String.prototype, "replace", {value:original, configurable:true, writable:true});
        if (text("a") !== "c!b") throw 5;
        var builtin = RegExp.prototype.exec;
        var previous;
        Object.defineProperty(RegExp.prototype, "exec", {configurable:true, get() {
            calls++;
            if (previous === this || this.lastIndex !== 0) throw 6;
            previous = this;
            this.lastIndex = 1;
            if (calls === 3) throw 78;
            return builtin;
        }});
        if (probe("zabc").index !== 1 || probe("abc") !== null) throw 7;
        try { probe("abc"); throw 8; } catch(e) { if(e !== 78) throw e; }
        Object.defineProperty(RegExp.prototype, "exec", {value:builtin, configurable:true, writable:true});
        Object.defineProperty(RegExp.prototype, "unset", {configurable:true, get() { ++saw; return this.source; }});
        if (missing() !== "abc" || last() !== 0 || probe("zabc").index !== 1) throw 9;
        globalThis.answer = count * 100 + calls * 10 + saw;
    "#;
    let bytes =
        ibex_compile::compile_source(src, &ibex_compile::CompileOptions::classic_script()).unwrap();
    let mut total = None;
    for stress in [false, true] {
        for step in [1, 3, 17, u64::MAX] {
            let mut vm = Vm::new(VmConfig {
                fuel_budget: step,
                lockdown: false,
                ..VmConfig::default()
            })
            .unwrap();
            vm.heap.gc_stress = stress;
            vm.state.gc_stress = u32::from(stress);
            let mut outcome = vm.run_module_stepped(bytes.clone()).unwrap();
            while matches!(outcome, RunOutcome::OutOfFuel) {
                outcome = vm.resume_with_fuel(step).unwrap();
            }
            assert!(matches!(outcome, RunOutcome::Completed(_)));
            assert_eq!(vm.get_global("answer").as_f64(), Some(231.0));
            assert_eq!(vm.fuel_spent(), *total.get_or_insert(vm.fuel_spent()));
        }
    }
}

// @ref LLP 0007.020#26-latin-1-string-splitting-and-replacement — charge each committed flat scan once.
#[test]
fn short_suffix_replacement_charges_hits_misses_and_empty_inputs() {
    let re = compile_regexp(r"1\d{2,}$", 0).unwrap();
    let entry = crate::fast_paths_w21::build_regexp_fast_entry_w21(&re, &mut Vec::new());
    assert_eq!((entry.kind, entry.flat_replace), (21, 1));
    let bytes = ibex_compile::compile_source(
        r#"
        const rx = /1\d{2,}$/;
        let n = 0;
        for (let i = 0; i < 50; i++) {
            n += "x1112".replace(rx, "!").length;
            n += "zzzz".replace(rx, "?").length;
            n += "".replace(rx, "$").length;
            n += "prefix1a".replace(rx, "?").length;
            n += "111".replace(rx, "r").length;
        }
        if ("café".replace(rx, "!") !== "café" ||
            "café1112".replace(rx, "!") !== "café!" ||
            "x1é1123".replace(rx, "!") !== "x1é!" ||
            "a?b?c".replace(/\?.*$/, "!") !== "a!" ||
            "a?b\nc?d".replace(/\?.*$/, "!") !== "a?b\nc!") {
            throw new Error("incorrect delimited suffix replacement");
        }
        globalThis.answer = n;
        "#,
        &Default::default(),
    )
    .unwrap();
    let run = |fuel_budget| {
        let mut vm = crate::Vm::new(crate::VmConfig { fuel_budget, ..Default::default() }).unwrap();
        vm.run_module(bytes.clone()).unwrap();
        assert_eq!(vm.get_global("answer").as_f64(), Some(750.0));
        vm.fuel_spent()
    };
    assert_eq!(run(u64::MAX), run(1_000_000));
}

// @ref LLP 0007.018#2.4 — flat exec misses and wide replacements use the Rust scan charges.
#[test]
fn class_misses_and_wide_replacements_agree_with_metered_execution() {
    let bytes = ibex_compile::compile_source(
        r#"
        function check(s, suffix, digits, letter, replacement) {
            const a = s.replace(suffix, replacement);
            const b = s.replace(digits, replacement);
            const c = s.replace(letter, replacement);
            const m = digits.exec(s);
            const n = letter.exec(s);
            return a.length * 3 + b.length + c.length + (m ? m.index : -1) + (n ? n.index : -1);
        }
        let sum = 0;
        for (const size of [0,1,2,3,7,8,15,16,18,31,32,33,47,59,62,63,64,65,95,96,97,
                            127,128,129,255,256,257,512,1025]) {
            const miss = "!".repeat(size);
            for (const re of [/^[A-Z]{2,4}$/, /red|blue/, /[a-z]/, /[0-9]+/, /ab+c/]) {
                if (re.exec(miss) !== null) throw "unexpected match";
            }
            const text = "a".repeat(size);
            for (const r of ["!", "🍏", "☄", "é", "$&", ""]) {
                sum += check(text + "/123", /\/\d+$/, /\d+/, /[,:]/, r);
                sum += check(text + "/xy", /\/\d+$/, /\d+/, /[,:]/, r);
                sum += check(text, /1\d{2,}$/, /\d+/, /[,:]/, r);
                sum += check(text + "x1112", /1\d{2,}$/, /[23]+/, /[,:]/, r);
            }
        }
        globalThis.answer = sum;
        "#,
        &Default::default(),
    )
    .unwrap();
    let run = |fuel_budget| {
        let mut vm = crate::Vm::new(crate::VmConfig { fuel_budget, ..Default::default() }).unwrap();
        vm.run_module(bytes.clone()).unwrap();
        assert_eq!(vm.get_global("answer").as_f64(), Some(469_762.0));
        vm.fuel_spent()
    };
    assert_eq!(run(u64::MAX), run(1_000_000));
}

#[test]
fn delimited_suffix_agrees_with_the_general_engine() {
    for (pattern, flags) in [
        (r"\?.*$", 0),
        (r"\?.+$", FLAG_S),
        (r"/\d+$", FLAG_G),
        (r"1\d{2,}$", 0),
        (r":\s*$", FLAG_U),
        (r":[^x]+$", 0),
        (r"a\w*$", 0),
        (r":\p{Letter}+$", FLAG_U),
        (r"bb*$", 0),
    ] {
        let re = compile_regexp(pattern, flags).unwrap();
        assert!(matches!(
            re.fast_matcher,
            crate::regexp_fast::FastMatcher::DelimitedSuffix { .. }
        ));
        let mut generic = compile_regexp(pattern, flags).unwrap();
        generic.fast_matcher = crate::regexp_fast::FastMatcher::None;
        generic.dfa = None;
        for text in [
            b"".as_slice(),
            b"?",
            b"??a?b",
            b"before?bad\rafter?ok",
            b"?bad\n",
            b"/2/135",
            b"/123x",
            b"/",
            b"/2\n",
            b"1112",
            b"1x112",
            b":\xa0",
            b"?\xe9",
            b"\xe9/123",
            b":\xe9",
            b"abca",
            b"bbb",
        ] {
            let input = RegExpInput::Latin1(text);
            for start in 0..=text.len() + 1 {
                let span =
                    |r: &CompiledRegExp| r.exec_at(input, start).unwrap().map(|m| (m.start, m.end));
                assert_eq!(span(&re), span(&generic), "{pattern} {text:?} {start}");
            }
            for global in [true, false] {
                let caps = |r: &CompiledRegExp| {
                    r.exec_all_flat_budgeted(input, global, 10000)
                        .0
                        .unwrap()
                        .caps
                };
                assert_eq!(caps(&re), caps(&generic), "{pattern} {text:?}");
            }
        }
    }
}

#[test]
fn regexp_literals_classes_groups_and_named_captures() {
    let re = compile_regexp(r"^(?<key>[a-z_]+)\s*=\s*(\d+)$", 0).unwrap();
    let m = re.exec_at(RegExpInput::Latin1(b"timeout_ms = 250"), 0).unwrap().unwrap();
    assert_eq!((m.start, m.end), (0, 16));
    assert_eq!(m.captures[1], Some((0, 10)));
    assert_eq!(m.captures[2], Some((13, 16)));
    assert_eq!(re.named_groups, vec![("key".to_string(), 1)]);
}

#[test]
fn regexp_lookahead_lookbehind_backref_and_zero_width_guard() {
    let re_la = compile_regexp(r"\d+(?=px)", 0).unwrap();
    let m = re_la.exec_at(RegExpInput::Latin1(b"10em 42px"), 0).unwrap().unwrap();
    assert_eq!((m.start, m.end), (5, 7));

    let re_lb = compile_regexp(r"(?<=\$)\d+", 0).unwrap();
    let m2 = re_lb.exec_at(RegExpInput::Latin1(b"EUR50 $199"), 0).unwrap().unwrap();
    assert_eq!((m2.start, m2.end), (7, 10));

    let re_br = compile_regexp(r"(\w+)=\1", FLAG_I).unwrap();
    let m3 = re_br.exec_at(RegExpInput::Latin1(b"Foo=foo"), 0).unwrap().unwrap();
    assert_eq!((m3.start, m3.end), (0, 7));

    // Zero-width repetition must terminate cleanly!
    let re_zw = compile_regexp(r"(a*)*b", 0).unwrap();
    let m4 = re_zw.exec_at(RegExpInput::Latin1(b"aaab"), 0).unwrap().unwrap();
    assert_eq!((m4.start, m4.end), (0, 4));
}

#[test]
fn regexp_multiline_sticky_and_utf16() {
    let re_m = compile_regexp(r"^#+\s+(.+)$", FLAG_M).unwrap();
    let m = re_m.exec_at(RegExpInput::Latin1(b"intro\n## Heading\nbody"), 0).unwrap().unwrap();
    assert_eq!(m.captures[1], Some((9, 16)));

    let re_y = compile_regexp(r"[a-z]+", FLAG_Y).unwrap();
    assert!(re_y.exec_at(RegExpInput::Latin1(b"123abc"), 0).unwrap().is_none());
    let my = re_y.exec_at(RegExpInput::Latin1(b"123abc"), 3).unwrap().unwrap();
    assert_eq!((my.start, my.end), (3, 6));

    // UTF-16 code-unit matching (no UTF-8 conversion!)
    let utf16: Vec<u8> = "héllo 世界"
        .encode_utf16()
        .flat_map(|u| u.to_le_bytes())
        .collect();
    let re_u = compile_regexp("世界", 0).unwrap();
    let mu = re_u.exec_at(RegExpInput::Utf16(&utf16), 0).unwrap().unwrap();
    assert_eq!((mu.start, mu.end), (6, 8));
}

#[test]
fn regexp_unicode_code_point_width_and_quantifiers() {
    let to_u16 = |s: &str| -> Vec<u8> {
        s.encode_utf16().flat_map(|u| u.to_le_bytes()).collect()
    };
    let emoji = to_u16("😀");
    let two_emoji = to_u16("😀😀");
    let mixed = to_u16("😀a😀");
    let emoji_x = to_u16("😀x");

    // Unicode Dot consumes one supplementary code point (2 UTF-16 units); non-Unicode consumes 1.
    let re_u_dot = compile_regexp("^.$", FLAG_U).unwrap();
    let m = re_u_dot.exec_at(RegExpInput::Utf16(&emoji), 0).unwrap().unwrap();
    assert_eq!((m.start, m.end), (0, 2));

    let re_dot_u = compile_regexp(".", FLAG_U).unwrap();
    let m2 = re_dot_u.exec_at(RegExpInput::Utf16(&emoji), 0).unwrap().unwrap();
    assert_eq!((m2.start, m2.end), (0, 2));

    let re_bmp_dot = compile_regexp("^.$", 0).unwrap();
    assert!(re_bmp_dot.exec_at(RegExpInput::Utf16(&emoji), 0).unwrap().is_none());
    let re_bmp_any = compile_regexp(".", 0).unwrap();
    let mb = re_bmp_any.exec_at(RegExpInput::Utf16(&emoji), 0).unwrap().unwrap();
    assert_eq!((mb.start, mb.end), (0, 1));

    // Captures + Greedy backtracking MUST NOT split a surrogate pair in Unicode mode!
    let re_cap_bt = compile_regexp("^(.+)(.)$", FLAG_U).unwrap();
    let mc = re_cap_bt.exec_at(RegExpInput::Utf16(&two_emoji), 0).unwrap().unwrap();
    assert_eq!(mc.captures[1], Some((0, 2)));
    assert_eq!(mc.captures[2], Some((2, 4)));
    let mm = re_cap_bt.exec_at(RegExpInput::Utf16(&mixed), 0).unwrap().unwrap();
    assert_eq!(mm.captures[1], Some((0, 3)));
    assert_eq!(mm.captures[2], Some((3, 5)));

    // Quantified bounds count code points in Unicode mode.
    let re_two = compile_regexp("^.{2}$", FLAG_U).unwrap();
    assert!(re_two.exec_at(RegExpInput::Utf16(&emoji), 0).unwrap().is_none());
    assert!(re_two.exec_at(RegExpInput::Utf16(&two_emoji), 0).unwrap().is_some());

    let re_two_plus = compile_regexp("^.{2,}$", FLAG_U).unwrap();
    assert!(re_two_plus.exec_at(RegExpInput::Utf16(&emoji), 0).unwrap().is_none());
    assert!(re_two_plus.exec_at(RegExpInput::Utf16(&two_emoji), 0).unwrap().is_some());

    // Character classes, negated classes, shorthands (\D, \W, \S), and lookbehind.
    let re_cls = compile_regexp("^[^a]$", FLAG_U).unwrap();
    assert_eq!(
        re_cls.exec_at(RegExpInput::Utf16(&emoji), 0).unwrap().map(|x| (x.start, x.end)),
        Some((0, 2))
    );
    let re_cls_bt = compile_regexp("^([^a]+)([^a])$", FLAG_U).unwrap();
    let mcb = re_cls_bt.exec_at(RegExpInput::Utf16(&two_emoji), 0).unwrap().unwrap();
    assert_eq!(mcb.captures[1], Some((0, 2)));
    assert_eq!(mcb.captures[2], Some((2, 4)));

    for pat in [r"^\D$", r"^\W$", r"^\S$"] {
        let r = compile_regexp(pat, FLAG_U).unwrap();
        let hit = r.exec_at(RegExpInput::Utf16(&emoji), 0).unwrap().unwrap();
        assert_eq!((hit.start, hit.end), (0, 2), "pattern {pat}");
    }
    let re_lb = compile_regexp("(?<=^.)x", FLAG_U).unwrap();
    let mlb = re_lb.exec_at(RegExpInput::Utf16(&emoji_x), 0).unwrap().unwrap();
    assert_eq!((mlb.start, mlb.end), (2, 3));

    // Non-Unicode quantified class still counts UTF-16 code units.
    let re_bmp_two = compile_regexp("^[^a]{2}$", 0).unwrap();
    assert!(re_bmp_two.exec_at(RegExpInput::Utf16(&emoji), 0).unwrap().is_some());
}

#[test]
fn regexp_charges_vm_fuel_and_exhausts_small_grant() {
    use crate::regexp_js;
    use crate::vm::{Vm, VmConfig, VmError};
    use ibex_bc::{Emitter, FuncBuild, ModuleBuilder, Opcode};
    use ibex_value::Value;

    // Build bytecode for: re.test("abca") using globals `re` and `s`.
    let mut mb = ModuleBuilder::new();
    let s_main = mb.intern_string("main");
    let s_re = mb.intern_string("re") as u16;
    let s_s = mb.intern_string("s") as u16;
    let s_test = mb.intern_string("test") as u16;
    let mut e = Emitter::new();
    // base=0: r0=callee(re.test), r1=this(re), r2=arg0(s)
    e.emit_u8_u16_u8(Opcode::GetGlobalById, 1, s_re, 0);
    e.emit_u8_u8_u16_u8(Opcode::GetById, 0, 1, s_test, 1);
    e.emit_u8_u16_u8(Opcode::GetGlobalById, 2, s_s, 2);
    e.emit_u8_u8_u8(Opcode::Call, 3, 0, 1);
    e.emit_u8(Opcode::Ret, 3);
    let fid = mb.add_function(FuncBuild {
        name_str: s_main,
        num_regs: 4,
        num_params: 0,
        num_ics: 3,
        num_upvalues: 0,
        flags: 0,
        code: e.finish(),
        handlers: vec![],
    });
    mb.set_entry(fid as u32);
    let bytes = mb.finish();

    // 1. Deliberately small grant (--fuel 1) exhausts cleanly and accounts fuel_spent == 1.
    let mut vm1 = Vm::new(VmConfig {
        fuel_budget: 1,
        ..VmConfig::default()
    })
    .unwrap();
    let re = regexp_js::alloc_regexp(&mut vm1, "^[abc]+$", "").unwrap();
    vm1.set_global("re", re).unwrap();
    let s = Value::from_string(vm1.alloc_str("abca").unwrap());
    vm1.set_global("s", s).unwrap();
    let err = vm1.run_module(bytes.clone()).unwrap_err();
    assert!(matches!(err, VmError::BudgetExceeded));
    assert_eq!(vm1.fuel_spent(), 1);
    assert_eq!(vm1.fuel_remaining(), 0);

    // 2. Generous grant succeeds and records exact deterministic fuel_spent > 0.
    let mut vm2 = Vm::new(VmConfig {
        fuel_budget: 200,
        ..VmConfig::default()
    })
    .unwrap();
    let re = regexp_js::alloc_regexp(&mut vm2, "^[abc]+$", "").unwrap();
    vm2.set_global("re", re).unwrap();
    let s = Value::from_string(vm2.alloc_str("abca").unwrap());
    vm2.set_global("s", s).unwrap();
    let res = vm2.run_module(bytes.clone()).unwrap();
    assert_eq!(res, Value::TRUE);
    let spent = vm2.fuel_spent();
    assert!(spent > 0);
    assert_eq!(vm2.fuel_remaining(), 200 - spent);

    // 3. Bulk string operations (`match`, `replace`, `split`) also charge host fuel and
    // preserve accounting when stopped early on a small grant!
    let mut vm3 = Vm::new(VmConfig {
        fuel_budget: 15,
        ..VmConfig::default()
    })
    .unwrap();
    let re_g = regexp_js::alloc_regexp(&mut vm3, "[a-z]+", "g").unwrap();
    let r_re = vm3.push_root(re_g);
    let long_s = Value::from_string(vm3.alloc_str("aa bb cc dd ee ff gg hh ii jj").unwrap());
    let r_s = vm3.push_root(long_s);
    let s_live = vm3.root_at(r_s);
    let re_live = vm3.root_at(r_re);
    assert!(regexp_js::string_match_regexp(&mut vm3, s_live, re_live).is_err());
    assert_eq!(vm3.fuel_spent(), 15);
    assert_eq!(vm3.fuel_remaining(), 0);
    vm3.pop_roots(r_re);
}

#[test]
fn string_match_all_lazy_iterator_and_unicode_empty() {
    use crate::collections::SYM_ITERATOR;
    use crate::object::get_prop_by_atom;
    use crate::regexp_js;
    use crate::vm::{Vm, VmConfig};
    use ibex_heap::{CellHeader, CellKind};
    use ibex_value::Value;

    let mut vm = Vm::new(VmConfig::default()).unwrap();
    let re = regexp_js::alloc_regexp(&mut vm, ".", "g").unwrap();
    let r_re = vm.push_root(re);
    let s = Value::from_string(vm.alloc_str("ab").unwrap());
    let r_s = vm.push_root(s);

    let (sv, rev) = (vm.root_at(r_s), vm.root_at(r_re));
    let it = regexp_js::string_match_all_regexp(&mut vm, sv, rev).unwrap();
    let r_it = vm.push_root(it);
    // Constructing the iterator must NOT scan eagerly (only O(1) setup property reads).
    assert!(vm.fuel_spent() <= 8, "unexpected eager scan fuel: {}", vm.fuel_spent());
    // Must NOT be an Array; must have `.next` function and `[Symbol.iterator]() === it`.
    let hdr = unsafe { *(vm.heap.ptr_to_raw(it.as_ptr().unwrap()) as *const CellHeader) };
    assert_eq!(hdr.kind(), Some(CellKind::Object));
    let a_next = vm.roots.atoms.intern("next");
    let a_val = vm.roots.atoms.intern("value");
    let a_done = vm.roots.atoms.intern("done");
    let a_iter = vm.roots.atoms.intern_symbol(SYM_ITERATOR);
    let it_v = vm.root_at(r_it);
    let next_fn = get_prop_by_atom(&mut vm, it_v, a_next);
    let r_next = vm.push_root(next_fn);
    let it_v = vm.root_at(r_it);
    let sym_fn = get_prop_by_atom(&mut vm, it_v, a_iter);
    let it_v = vm.root_at(r_it);
    let self_it = vm.call_value(sym_fn, it_v, &[]).unwrap();
    assert_eq!(self_it.raw(), vm.root_at(r_it).raw());
    let fuel_before_step1 = vm.fuel_spent();

    // Step 1 -> "a"
    let (nf, it_v) = (vm.root_at(r_next), vm.root_at(r_it));
    let step1 = vm.call_value(nf, it_v, &[]).unwrap();
    let r_st = vm.push_root(step1);
    let st_v = vm.root_at(r_st);
    assert_eq!(get_prop_by_atom(&mut vm, st_v, a_done), Value::FALSE);
    let st_v = vm.root_at(r_st);
    let m1 = get_prop_by_atom(&mut vm, st_v, a_val);
    let m1_0 = crate::object::array_get(&vm, m1.as_ptr().unwrap(), 0);
    assert_eq!(vm.format_value(m1_0), "a");
    let fuel_after_1 = vm.fuel_spent();
    assert!(fuel_after_1 > fuel_before_step1);
    vm.pop_roots(r_st);

    // Step 2 -> "b"
    let (nf, it_v) = (vm.root_at(r_next), vm.root_at(r_it));
    let step2 = vm.call_value(nf, it_v, &[]).unwrap();
    let r_st2 = vm.push_root(step2);
    let st_v = vm.root_at(r_st2);
    assert_eq!(get_prop_by_atom(&mut vm, st_v, a_done), Value::FALSE);
    let st_v = vm.root_at(r_st2);
    let m2 = get_prop_by_atom(&mut vm, st_v, a_val);
    let m2_0 = crate::object::array_get(&vm, m2.as_ptr().unwrap(), 0);
    assert_eq!(vm.format_value(m2_0), "b");
    vm.pop_roots(r_st2);

    // Step 3 -> done = true, value = undefined; Step 4 stays terminal without extra fuel!
    let (nf, it_v) = (vm.root_at(r_next), vm.root_at(r_it));
    let step3 = vm.call_value(nf, it_v, &[]).unwrap();
    assert_eq!(get_prop_by_atom(&mut vm, step3, a_done), Value::TRUE);
    let fuel_at_done = vm.fuel_spent();
    let (nf, it_v) = (vm.root_at(r_next), vm.root_at(r_it));
    let step4 = vm.call_value(nf, it_v, &[]).unwrap();
    assert_eq!(get_prop_by_atom(&mut vm, step4, a_done), Value::TRUE);
    assert_eq!(vm.fuel_spent(), fuel_at_done);
    vm.pop_roots(r_re);

    // Empty Unicode matches on "😀" advance by full surrogate pair -> indices [0, 2].
    let re_u = regexp_js::alloc_regexp(&mut vm, "(?:)", "gu").unwrap();
    let r_reu = vm.push_root(re_u);
    let s_u = Value::from_string(vm.alloc_str("😀").unwrap());
    let r_su = vm.push_root(s_u);
    let (suv, reuv) = (vm.root_at(r_su), vm.root_at(r_reu));
    let it_u = regexp_js::string_match_all_regexp(&mut vm, suv, reuv).unwrap();
    let r_itu = vm.push_root(it_u);
    let itu_v = vm.root_at(r_itu);
    let next_u = get_prop_by_atom(&mut vm, itu_v, a_next);
    let r_nu = vm.push_root(next_u);
    let a_idx = vm.roots.atoms.intern("index");
    let mut indices = Vec::new();
    loop {
        let (nuf, itu_v) = (vm.root_at(r_nu), vm.root_at(r_itu));
        let st = vm.call_value(nuf, itu_v, &[]).unwrap();
        let r_s = vm.push_root(st);
        let sv = vm.root_at(r_s);
        if get_prop_by_atom(&mut vm, sv, a_done) == Value::TRUE {
            vm.pop_roots(r_s);
            break;
        }
        let sv = vm.root_at(r_s);
        let mv = get_prop_by_atom(&mut vm, sv, a_val);
        indices.push(get_prop_by_atom(&mut vm, mv, a_idx).as_f64().unwrap() as usize);
        vm.pop_roots(r_s);
    }
    assert_eq!(indices, vec![0, 2]);
    vm.pop_roots(r_reu);
}

#[test]
fn regexp_astral_unicode_ranges_and_anchored_alt() {
    let emoji_src = r"(?:[0-9#*]\uFE0F?\u20E3|[\u{1F1E6}-\u{1F1FF}]{2}|\p{Extended_Pictographic}\uFE0F?[\u{1F3FB}-\u{1F3FF}]?(?:[\u{E0020}-\u{E007E}]+\u{E007F})?(?:\u200D\p{Extended_Pictographic}\uFE0F?[\u{1F3FB}-\u{1F3FF}]?)*)";
    let re = compile_regexp(emoji_src, FLAG_U | FLAG_Y).expect("emoji regex must compile");
    for sample in ["🇺🇸", "👋🏽", "👩‍💻", "🏴\u{E0067}\u{E0062}\u{E0073}\u{E0063}\u{E0074}\u{E007F}"] {
        let units: Vec<u16> = sample.encode_utf16().collect();
        let raw: Vec<u8> = units.iter().flat_map(|u| u.to_le_bytes()).collect();
        let m = re.exec_at(RegExpInput::Utf16(&raw), 0).unwrap().expect("must match emoji");
        assert_eq!((m.start, m.end), (0, units.len()), "full match for {sample}");
    }
    // Anchored alternation (`^a|^b`) must set `anchored_start` so failed match does not rescan.
    let anchored = compile_regexp(r"^\b_foo|^\*bar", 0).unwrap();
    assert!(anchored.anchored_start, "all-anchored alternation must set anchored_start");
    let unanchored = compile_regexp(r"^foo|bar", 0).unwrap();
    assert!(!unanchored.anchored_start);
}

#[test]
fn regexp_bounded_quantifier_loops_and_optional_prefix_mask() {
    // Large bounded quantifiers (> 1024) compile compactly without unrolling blowup.
    let re_big = compile_regexp(r"a{1500,1800}", 0).expect("large bounded quantifier");
    assert!(re_big.ops.len() < 32, "must use counter loop, not unrolling: {}", re_big.ops.len());
    let big_s = "a".repeat(2000);
    let m = re_big.exec_at(RegExpInput::Latin1(big_s.as_bytes()), 0).unwrap().unwrap();
    assert_eq!((m.start, m.end), (0, 1800));

    let re_lazy = compile_regexp(r"a{1500,1800}?", 0).unwrap();
    let m = re_lazy.exec_at(RegExpInput::Latin1(big_s.as_bytes()), 0).unwrap().unwrap();
    assert_eq!((m.start, m.end), (0, 1500));

    // Capture clearing & backtracking across bounded counter loops.
    let re_cap = compile_regexp(r"(?:(a)|(b)){2}", 0).unwrap();
    let m = re_cap.exec_at(RegExpInput::Latin1(b"ab"), 0).unwrap().unwrap();
    assert_eq!((m.start, m.end), (0, 2));
    assert_eq!(m.captures[1], None);
    assert_eq!(m.captures[2], Some((1, 2)));

    let re_nested = compile_regexp(r"(?:a{1,3}){2,4}c", 0).unwrap();
    let m = re_nested.exec_at(RegExpInput::Latin1(b"aaaaac"), 0).unwrap().unwrap();
    assert_eq!((m.start, m.end), (0, 6));

    // Marked-style `!?\[...]{0,999}` optional prefix must populate `first_ascii_mask`.
    let re_opt = compile_regexp(r"!?\[([a-z]{0,999})\]", 0).unwrap();
    assert!(re_opt.has_first_ascii_mask);
    assert!(re_opt.ops.len() < 48);
    let m = re_opt.exec_at(RegExpInput::Latin1(b"hello ![world] tail"), 0).unwrap().unwrap();
    assert_eq!((m.start, m.end), (6, 14));
    assert_eq!(m.captures[1], Some((8, 13)));
}

#[test]
fn regexp_default_ignorable_code_point_and_table_budget() {
    use crate::regexp_unicode::{UNICODE_TABLE_BYTES, UnicodeProperty};
    const {
        assert!(
            UNICODE_TABLE_BYTES < 20 * 1024,
            "UNICODE_TABLE_BYTES must stay < 20 KiB"
        );
    }
    let p = UnicodeProperty::parse("Default_Ignorable_Code_Point").expect("parse DI");
    assert_eq!(UnicodeProperty::parse("DI").unwrap(), p);
    for cp in [0x00AD, 0x034F, 0x061C, 0x200B, 0x200D, 0x2060, 0xFE0F, 0xFEFF, 0xE0001] {
        assert!(p.matches(cp), "expected U+{cp:04X} to match Default_Ignorable_Code_Point");
    }
    for cp in [0x0020, 0x0041, 0x007A, 0x00A0, 0x200A, 0x3000, 0x1F680] {
        assert!(!p.matches(cp), "expected U+{cp:04X} NOT to match Default_Ignorable_Code_Point");
    }
    let re = compile_regexp(r"^\p{Default_Ignorable_Code_Point}$", FLAG_U).unwrap();
    let zwsp: Vec<u8> = [0x200Bu16].iter().flat_map(|u| u.to_le_bytes()).collect();
    assert!(re.exec_at(RegExpInput::Utf16(&zwsp), 0).unwrap().is_some());
    assert!(re.exec_at(RegExpInput::Latin1(b"a"), 0).unwrap().is_none());
}

#[test]
fn regexp_exec_commits_fuel_and_last_index_only_when_the_result_fits() {
    use crate::object::{array_get, get_prop_by_atom};
    use crate::regexp_es2024::try_exec;
    use crate::regexp_js::{alloc_regexp, builtin_regexp_exec, set_regexp_last_index};
    use crate::{Vm, VmConfig};
    use ibex_value::Value;

    let mut vm = Vm::new(VmConfig::default()).unwrap();
    vm.heap.gc_stress = false;
    vm.state.gc_stress = 0;
    let a_index = vm.roots.atoms.intern("lastIndex");
    let re = alloc_regexp(&mut vm, r"(\w+):([^;]*)(;(\d+))?", "y").unwrap();
    let rx = vm.push_root(re);
    let s = Value::from_string(vm.alloc_str("abc:key;42").unwrap());
    let arg = vm.push_root(s);
    // Warm the match properties shape through the rooted path.
    let re = vm.root_at(rx);
    let before = vm.fuel_spent();
    builtin_regexp_exec(&mut vm, re, &[s]).unwrap();
    let cost = vm.fuel_spent() - before;
    let re = vm.root_at(rx);
    set_regexp_last_index(&mut vm, re.as_ptr().unwrap(), Value::from_f64(0.0)).unwrap();
    let (re, s) = (vm.root_at(rx), vm.root_at(arg));
    let before = vm.fuel_spent();
    let limit = vm.state.nursery_end;
    vm.state.nursery_end = vm.state.nursery_ptr;
    assert_eq!(try_exec(&mut vm, re, s, false), None);
    vm.state.nursery_end = limit;
    vm.set_fuel_budget(200);
    assert_eq!(try_exec(&mut vm, re, s, false), None);
    vm.set_fuel_budget(u64::MAX);
    assert_eq!(vm.fuel_spent(), before);
    assert_eq!(get_prop_by_atom(&mut vm, re, a_index), Value::from_f64(0.0));

    let m = try_exec(&mut vm, re, s, false).unwrap();
    assert_eq!(vm.fuel_spent() - before, cost);
    let key = array_get(&vm, m.as_ptr().unwrap(), 2);
    assert_eq!(vm.format_value(key), "key");
    assert_eq!(get_prop_by_atom(&mut vm, re, a_index), Value::from_f64(10.0));
    assert_eq!(try_exec(&mut vm, re, s, false), Some(Value::NULL));
    assert_eq!(get_prop_by_atom(&mut vm, re, a_index), Value::from_f64(0.0));
    vm.pop_roots(rx);
}

#[test]
fn unread_exec_preserves_exact_spans_and_charges() {
    use crate::regexp_exec::ExecScratch;
    let input = RegExpInput::Latin1(b"abbbb abab abc:456");
    for pattern in [r"a|ab", r"ab+", r"\w+:\d+", r"(ab)\1", r"(?<=b)c", r"(z)?"] {
        let re = compile_regexp(pattern, 0).unwrap();
        let mut scratch = ExecScratch::default();
        for start in [0, 2, 7, input.len(), input.len() + 1] {
            for budget in 0..=128 {
                let (full, full_cost) =
                    re.exec_at_budgeted_with_scratch(input, start, budget, &mut scratch);
                let (end, end_cost) =
                    re.end_at_budgeted_with_scratch(input, start, budget, &mut scratch, true);
                assert_eq!(
                    full_cost, end_cost,
                    "{pattern} start={start}, budget={budget}"
                );
                match (full, end) {
                    (Ok(m), Ok(e)) => assert_eq!(m.map(|r| r.end), e),
                    (Err(RegExpError::BudgetExceeded), Err(RegExpError::BudgetExceeded)) => {}
                    pair => panic!("{pattern} {pair:?}"),
                }
            }
        }
    }
}

#[test]
fn only_unused_native_results_can_skip_the_match_array() {
    use crate::{Vm, VmConfig};
    use ibex_value::Value;
    let bytes = ibex_compile::compile_source(
        r#"
        function ignore(r, s) { r.exec(s); }
        function observe(r, s) { const result = r.exec(s); return result[2]; }
        const re = /(ab):([0-9]+)/g;
        // The first real match initializes the shared match-array layout.
        if (observe(/(ab):([0-9]+)/, "ab:7") !== "7") throw "warmup";
        ignore(re, 'ab:123');
        const end = re.lastIndex;
        ignore(re, 'abc');
        const reset = re.lastIndex;
        const captured = observe(re, 'ab:456');
        let hits = 0;
        re.exec = () => { hits++; throw 42; };
        try { ignore(re, 'ab:7'); } catch (e) { hits += e; }
        globalThis.result = end + reset + +captured + hits;
    "#,
        &Default::default(),
    )
    .unwrap();
    let run = |jit: bool, budget| {
        let mut vm = Vm::new(VmConfig {
            lockdown: false,
            fuel_budget: budget,
            ..Default::default()
        })
        .unwrap();
        vm.heap.gc_stress = false;
        vm.state.gc_stress = 0;
        #[cfg(not(feature = "jit"))]
        assert!(!jit);
        #[cfg(feature = "jit")]
        if jit {
            vm.jit_compile_hook = Some(Box::new(|_, _, _| None));
        }
        thread_local! { static SKIPPED: std::cell::Cell<u32> = const { std::cell::Cell::new(0) }; }
        vm.get_empty_str().unwrap();
        SKIPPED.set(0);
        vm.regexp_trial.as_mut().unwrap().exec = |vm, rx, s, discard| {
            let v = crate::regexp_es2024::try_exec(vm, rx, s, discard);
            if discard && v == Some(Value::UNDEFINED) {
                SKIPPED.set(SKIPPED.get() + 1);
            }
            v
        };
        vm.run_module(bytes.clone()).unwrap();
        assert_eq!(SKIPPED.get(), if budget == u64::MAX { 2 } else { 0 });
        assert_eq!(vm.get_global("result").as_f64(), Some(505.0));
        vm.fuel_spent()
    };
    let full = run(false, 100_000);
    assert_eq!(run(false, u64::MAX), full);
    #[cfg(feature = "jit")]
    assert_eq!(run(true, u64::MAX), full);
}

#[test]
fn unread_replace_skips_only_the_unobserved_output() {
    use crate::{Vm, VmConfig};
    let bytes = ibex_compile::compile_source(
        r#"
        function ignore(s, r) { s.replace(r, ""); }
        function observe(s, r) { return s.replace(r, ""); }
        const text = "a-b-c-d-e-f-g-h";
        const r = /(-)(?=[a-z])/g;
        r.lastIndex = 5;
        ignore(text, r);
        let score = r.lastIndex;
        if (observe(text, r) !== "abcdefgh") throw "lost output";
        const local = /([ab])\1/;
        local.lastIndex = 9;
        ignore("aaa", local);
        score += local.lastIndex;
        ignore("aba", /(?:)/g);
        const sticky = /b/y;
        sticky.lastIndex = 1;
        ignore("aba", sticky);
        score += sticky.lastIndex;
        ignore(text, { [Symbol.replace]() { score += 10; } });
        r.exec = function() { score += 100; throw "done"; };
        try { ignore(text, r); } catch (e) { if (e !== "done") throw e; }
        globalThis.result = score;
    "#,
        &Default::default(),
    )
    .unwrap();
    let run = |budget| {
        let mut vm = Vm::new(VmConfig {
            lockdown: false,
            fuel_budget: budget,
            ..Default::default()
        })
        .unwrap();
        vm.heap.gc_stress = false;
        vm.state.gc_stress = 0;
        let start = vm.state.nursery_ptr;
        vm.run_module(bytes.clone()).unwrap();
        assert_eq!(vm.get_global("result").as_f64(), Some(121.0));
        (vm.fuel_spent(), vm.state.nursery_ptr - start)
    };
    let (ticks, bytes) = run(100_000);
    let (actual, used) = run(u64::MAX);
    assert_eq!(ticks, actual);
    assert!(used < bytes, "the unused string should not have been allocated");
}

#[test]
fn wide_replace_keeps_small_heaps_on_the_rooted_path() {
    use crate::regexp_trial::discard_replace;
    use crate::object::get_prop_by_atom;
    use crate::regexp_js::{alloc_regexp, set_regexp_last_index};
    use crate::{Vm, VmConfig};
    use ibex_value::Value;

    for (mib, expected) in [(32, None), (64, Some(()))] {
        let mut vm = Vm::new(VmConfig {
            max_heap_bytes: mib * 1024 * 1024,
            ..VmConfig::default()
        })
        .unwrap();
        vm.heap.gc_stress = false;
        vm.state.gc_stress = 0;
        let key = vm.roots.atoms.intern("lastIndex");
        let rx = alloc_regexp(&mut vm, "a+", "g").unwrap();
        let root = vm.push_root(rx);
        let text = Value::from_string(vm.alloc_str("a😀").unwrap());
        let rx = vm.root_at(root);
        set_regexp_last_index(&mut vm, rx.as_ptr().unwrap(), Value::from_f64(9.0)).unwrap();
        let before = vm.fuel_spent();
        let rep = Value::from_string(vm.roots.empty_str);
        assert_eq!(discard_replace(&mut vm, text, rx, rep), expected);
        assert_eq!(vm.fuel_spent() > before, expected.is_some());
        let last = if expected.is_some() { 0.0 } else { 9.0 };
        assert_eq!(get_prop_by_atom(&mut vm, rx, key), Value::from_f64(last));
        vm.pop_roots(root);
    }
}

#[test]
fn unread_replace_declines_before_charging_or_resetting_last_index() {
    use crate::regexp_trial::discard_replace;
    use crate::object::get_prop_by_atom;
    use crate::regexp_js::{alloc_regexp, set_regexp_last_index, string_replace_regexp};
    use crate::{InterruptHandle, Vm, VmConfig};
    use ibex_value::Value;

    let mut vm = Vm::new(VmConfig::default()).unwrap();
    vm.heap.gc_stress = false;
    vm.state.gc_stress = 0;
    let key = vm.roots.atoms.intern("lastIndex");
    let rx = alloc_regexp(&mut vm, "(?=b)|a+", "g").unwrap();
    let root = vm.push_root(rx);
    let s = Value::from_string(vm.alloc_str("aababb").unwrap());
    let text = vm.push_root(s);
    let rep = Value::from_string(vm.alloc_str("literal").unwrap());
    let arg = vm.push_root(rep);
    let sub = Value::from_string(vm.alloc_str("$&").unwrap());
    let (rx, s, rep) = (vm.root_at(root), vm.root_at(text), vm.root_at(arg));
    set_regexp_last_index(&mut vm, rx.as_ptr().unwrap(), Value::from_f64(9.0)).unwrap();
    let before = vm.fuel_spent();
    assert_eq!(discard_replace(&mut vm, s, rx, sub), None);
    vm.set_fuel_budget(1);
    assert_eq!(discard_replace(&mut vm, s, rx, rep), None);
    vm.set_fuel_budget(u64::MAX);
    vm.set_interrupt_handle(Some(InterruptHandle::new()));
    assert_eq!(discard_replace(&mut vm, s, rx, rep), None);
    vm.set_interrupt_handle(None);
    vm.set_deadline(Some(std::time::Instant::now()));
    assert_eq!(discard_replace(&mut vm, s, rx, rep), None);
    vm.set_deadline(None);
    let end = vm.state.nursery_end;
    vm.state.nursery_end = vm.state.nursery_ptr;
    assert_eq!(discard_replace(&mut vm, s, rx, rep), None);
    vm.state.nursery_end = end;
    assert_eq!(vm.fuel_spent(), before);
    assert_eq!(get_prop_by_atom(&mut vm, rx, key), Value::from_f64(9.0));

    assert_eq!(discard_replace(&mut vm, s, rx, rep), Some(()));
    assert_eq!(get_prop_by_atom(&mut vm, rx, key), Value::from_f64(0.0));
    let after = vm.fuel_spent();
    string_replace_regexp(&mut vm, s, rx, rep, false).unwrap();
    let cost = after - before;
    assert_eq!(cost, vm.fuel_spent() - after);

    // Repeated trials on a promoted string still owe each charge and reset.
    vm.collect_minor().unwrap();
    let (rx, s, rep) = (vm.root_at(root), vm.root_at(text), vm.root_at(arg));
    for _ in 0..80 {
        set_regexp_last_index(&mut vm, rx.as_ptr().unwrap(), Value::from_f64(9.0)).unwrap();
        let before = vm.fuel_spent();
        assert_eq!(discard_replace(&mut vm, s, rx, rep), Some(()));
        assert_eq!(vm.fuel_spent() - before, cost);
        assert_eq!(get_prop_by_atom(&mut vm, rx, key), Value::from_f64(0.0));
    }
    // Even an empty literal and a hot charge require output capacity
    // before a replay can reset lastIndex.
    let empty = Value::from_string(vm.roots.empty_str);
    set_regexp_last_index(&mut vm, rx.as_ptr().unwrap(), Value::from_f64(9.0)).unwrap();
    let before = vm.fuel_spent();
    let limit = vm.state.nursery_end;
    vm.state.nursery_end = vm.state.nursery_ptr;
    assert_eq!(discard_replace(&mut vm, s, rx, empty), None);
    vm.state.nursery_end = limit;
    assert_eq!(vm.fuel_spent(), before);
    assert_eq!(get_prop_by_atom(&mut vm, rx, key), Value::from_f64(9.0));
    assert_eq!(discard_replace(&mut vm, s, rx, empty), Some(()));
    assert_eq!(vm.fuel_spent() - before, cost);
    assert_eq!(get_prop_by_atom(&mut vm, rx, key), Value::from_f64(0.0));
    vm.set_fuel_budget(1);
    assert_eq!(discard_replace(&mut vm, s, rx, rep), None);
    vm.pop_roots(root);
}

#[test]
fn unread_trial_costs_follow_string_lifetimes_and_program_identity() {
    use crate::regexp_exec::ExecScratch;
    use crate::{Vm, VmConfig};
    use ibex_value::Value;

    let mut vm = Vm::new(VmConfig::default()).unwrap();
    vm.heap.gc_stress = false;
    vm.state.gc_stress = 0;
    let mut scratch = ExecScratch::default();
    let young = vm.alloc_str("first subject").unwrap();
    let root = vm.push_root(Value::from_string(young));
    assert!(vm.heap.is_nursery(young));
    for n in 64..192 {
        assert_eq!(scratch.trial_cost(&vm.heap, 1, young, Trial::Exec, |_| Some(n)), Some(n));
    }
    assert_eq!(scratch.cached_cost(&vm.heap, 1, young, Trial::Exec), None);
    vm.collect_minor().unwrap();
    let old = vm.root_at(root).as_ptr().unwrap();
    assert!(!vm.heap.is_nursery(old));
    let warm = |scratch: &mut ExecScratch| {
        for _ in 0..128 {
            assert_eq!(scratch.trial_cost(&vm.heap, 1, old, Trial::Exec, |_| Some(199)), Some(199));
        }
    };
    warm(&mut scratch);
    if std::env::var_os("IBEX_JIT_NO_TRIAL_COSTS").is_none() {
        assert_eq!(scratch.trial_cost(&vm.heap, 1, old, Trial::Exec, |_| None), Some(199));
        if std::env::var_os("IBEX_JIT_NO_TRIAL_REPLAY").is_none() {
            assert_eq!(scratch.cached_cost(&vm.heap, 1, old, Trial::Exec), Some(199));
        }
    }
    for (id, mode) in [
        (1, Trial::Replace), (1, Trial::Split), (2, Trial::Exec), (65537, Trial::Exec),
    ] {
        assert_eq!(scratch.cached_cost(&vm.heap, id, old, mode), None);
        assert_eq!(scratch.trial_cost(&vm.heap, id, old, mode, |_| None), None);
        assert_eq!(scratch.trial_cost(&vm.heap, id, old, mode, |_| Some(35)), Some(35));
    }
    scratch.reset_for_reuse();
    assert_eq!(scratch.cached_cost(&vm.heap, 1, old, Trial::Exec), None);
    assert_eq!(scratch.trial_cost(&vm.heap, 1, old, Trial::Exec, |_| None), None);
    warm(&mut scratch);
    // Two major collections can return a string to its original offset.
    vm.collect_major().unwrap();
    vm.collect_major().unwrap();
    let live = vm.root_at(root).as_ptr().unwrap();
    assert_eq!(scratch.cached_cost(&vm.heap, 1, live, Trial::Exec), None);
    assert_eq!(scratch.trial_cost(&vm.heap, 1, live, Trial::Exec, |_| None), None);
    vm.pop_roots(root);
}

#[test]
fn unread_indexed_exec_keeps_the_actual_end_and_charge() {
    use crate::object::get_prop_by_atom;
    use crate::regexp_es2024::{TRIAL_STEPS, try_exec};
    use crate::regexp_js::{alloc_regexp, set_regexp_last_index};
    use crate::{Vm, VmConfig};
    use ibex_value::Value;

    let mut vm = Vm::new(VmConfig::default()).unwrap();
    vm.heap.gc_stress = false;
    vm.state.gc_stress = 0;
    let key = vm.roots.atoms.intern("lastIndex");
    assert!(Trial::exec(1024, 1).is_none());
    assert!(Trial::exec(1, 64).is_none());
    let ptr = vm.alloc_str("abbb").unwrap();
    let subject = vm.push_root(Value::from_string(ptr));
    // Initialize the array layout through the same path as the first real match.
    vm.get_empty_str().unwrap();
    let warm = alloc_regexp(&mut vm, "a", "").unwrap();
    let text = vm.root_at(subject);
    crate::regexp_js::builtin_regexp_exec(&mut vm, warm, &[text]).unwrap();
    vm.collect_minor().unwrap();
    for (flags, bits) in [("g", FLAG_G), ("y", FLAG_Y)] {
        for source in ["(?=abbb)|b+", "b+", "z+", "(?=abbb)abbb", "(?=bbb)bbb"] {
            let compiled = compile_regexp(source, bits).unwrap();
            let re = alloc_regexp(&mut vm, source, flags).unwrap();
            let root = vm.push_root(re);
            for start in [0; 80].into_iter().chain([-2, 1, 0, 2, 4, 5, 63, 64, 65, 1, 2, 4, 0]) {
                let (m, cost) = compiled.exec_at_budgeted(
                    RegExpInput::Latin1(b"abbb"), start.max(0) as usize, TRIAL_STEPS,
                );
                let end = m.unwrap().map_or(0, |m| m.end);
                let rx = vm.root_at(root);
                set_regexp_last_index(&mut vm, rx.as_ptr().unwrap(), Value::from_f64(start as f64)).unwrap();
                let (rx, s) = (vm.root_at(root), vm.root_at(subject));
                let before = vm.fuel_spent();
                assert_eq!(try_exec(&mut vm, rx, s, true), Some(Value::UNDEFINED));
                assert_eq!(vm.fuel_spent() - before, cost as u64);
                assert_eq!(get_prop_by_atom(&mut vm, rx, key), Value::from_f64(end as f64));
            }
            let start = usize::from(source == "(?=bbb)bbb");
            if matches!(source, "(?=abbb)abbb" | "(?=bbb)bbb")
                && ["COSTS", "REPLAY", "ZERO", "END"]
                    .iter()
                    .all(|flag| std::env::var_os(format!("IBEX_JIT_NO_TRIAL_{flag}")).is_none())
                && (start == 0 || std::env::var_os("IBEX_JIT_NO_TRIAL_START").is_none())
            {
                let (id, _) = vm.regexps.compile_or_get(source, bits).unwrap();
                let (key, trial) = Trial::exec(id, start).unwrap();
                let text = vm.root_at(subject).as_ptr().unwrap();
                let scratch = vm.regexp_scratch.as_ref().unwrap();
                let entry = scratch.cached_cost(&vm.heap, key, text, trial).unwrap();
                let (_, cost) = compiled.exec_at_budgeted(RegExpInput::Latin1(b"abbb"), start, TRIAL_STEPS);
                assert_eq!(crate::regexp_exec::ExecScratch::unpack_indexed(entry), (4, cost));
            }
            vm.pop_roots(root);
        }
    }
    vm.pop_roots(subject);
}

// @ref LLP 0003#2 — admit longer scans only where the complete charge fits.
#[test]
fn promoted_global_replacements_keep_the_full_charge_and_decline_atomically() {
    use crate::regexp_trial::discard_replace;
    use crate::object::get_prop_by_atom;
    use crate::regexp_js::{alloc_regexp, set_regexp_last_index, string_replace_regexp};
    use crate::{Vm, VmConfig};
    use ibex_value::Value;

    let mut vm = Vm::new(VmConfig::default()).unwrap();
    vm.heap.gc_stress = false;
    vm.state.gc_stress = 0;
    let key = vm.roots.atoms.intern("lastIndex");
    let rx = alloc_regexp(&mut vm, "(a)(b)", "g").unwrap();
    let root = vm.push_root(rx);
    for repeats in [900, 1500] {
        let subject = Value::from_string(vm.alloc_str(&"ab".repeat(repeats)).unwrap());
        let slot = vm.push_root(subject);
        let empty = Value::from_string(vm.roots.empty_str);
        let before = vm.fuel_spent();
        let rx = vm.root_at(root);
        assert_eq!(discard_replace(&mut vm, subject, rx, empty), None);
        assert_eq!(vm.fuel_spent(), before);
        vm.collect_minor().unwrap();
        let (rx, subject) = (vm.root_at(root), vm.root_at(slot));
        let empty = Value::from_string(vm.roots.empty_str);
        let before = vm.fuel_spent();
        string_replace_regexp(&mut vm, subject, rx, empty, false).unwrap();
        let expected = vm.fuel_spent() - before;
        assert!(expected > 4096);
        assert_eq!(expected <= 16_384, repeats == 900);
        let fits = repeats == 900
            && std::env::var_os("IBEX_JIT_NO_LONG_SCAN").is_none()
            && std::env::var_os("IBEX_JIT_NO_TRIAL_COSTS").is_none();
        for _ in 0..if fits { 68 } else { 1 } {
            let (rx, subject) = (vm.root_at(root), vm.root_at(slot));
            set_regexp_last_index(&mut vm, rx.as_ptr().unwrap(), Value::from_f64(9.0)).unwrap();
            let before = vm.fuel_spent();
            assert_eq!(discard_replace(&mut vm, subject, rx, empty), fits.then_some(()));
            assert_eq!(vm.fuel_spent() - before, if fits { expected } else { 0 });
            let last = if fits { 0.0 } else { 9.0 };
            assert_eq!(get_prop_by_atom(&mut vm, rx, key), Value::from_f64(last));
        }
        vm.pop_roots(slot);
    }
    vm.pop_roots(root);
}

#[cfg(feature = "jit")]
#[test]
fn direct_regexp_calls_preserve_results_and_fuel_on_misses_and_fallbacks() {
    use crate::{Vm, VmConfig};
    let bytes = ibex_compile::compile_source(
        r#"
        const text = "plain";
        if (/[,:]/.exec(text) !== null) throw 1;
        const re = /[,:]/g;
        re.lastIndex = 3;
        if (text.replace(re, "") !== text || re.lastIndex !== 0) throw 2;
        const m = re.exec("a,b");
        if (m.index !== 1 || re.lastIndex !== 2) throw 3;
        if ("a,b".replace(re, "/") !== "a/b" || re.lastIndex !== 0) throw 4;
        if ("abc".replace("b", "B") !== "aBc") throw 5;
        if (/b/.exec("abc", "extra").index !== 1) throw 8;
        if ("abc".replace(/b/, "B", 3) !== "aBc") throw 9;
        if (!/b/.test("abc") || "abc".match(/b/)[0] !== "b") throw 10;
        let calls = 0;
        const arg = { toString() { calls++; return "a,b"; } };
        if (re.exec(arg).index !== 1 || calls !== 1 || re.lastIndex !== 2) throw 11;
        const out = "a,b:c".replace(re, s => { calls++; return s + "!"; });
        if (out !== "a,!b:!c" || calls !== 3 || re.lastIndex !== 0) throw 12;
        const other = { exec(x) { return x; }, replace(x, y) { return y; } };
        if (other.exec(9) !== 9 || other.replace(re, 8) !== 8) throw 13;
        let n = 0;
        re.exec = () => { n++; throw 6; };
        try { text.replace(re, ""); } catch (x) { n += x; }
        if (n !== 7) throw 7;
        globalThis.done = true;
        "#,
        &Default::default(),
    )
    .unwrap();
    let run = |no_regexp_route, fuel_budget| {
        let mut vm = Vm::new(VmConfig {
            lockdown: false,
            fuel_budget,
            ..Default::default()
        })
        .unwrap();
        vm.state.no_regexp_route = no_regexp_route;
        let result = vm.run_module(bytes.clone());
        if fuel_budget == u64::MAX {
            result.as_ref().unwrap();
            assert_eq!(vm.get_global("done"), ibex_value::Value::TRUE);
        }
        (result.is_ok(), vm.fuel_spent(), vm.fuel_remaining())
    };
    let expected = run(1, u64::MAX);
    assert_eq!(run(0, u64::MAX), expected);
    for grant in [1, expected.1 / 2, expected.1 - 1, expected.1, expected.1 * 2] {
        assert_eq!(run(0, grant), run(1, grant));
    }
}

// @ref LLP 0003#2 — the first compilation can move all three arguments.
fn check_regexp_cache_pressure(ctor: bool, keep_live: bool) {
    use crate::iter_ops::builtin_regexp_lit_test;
    use crate::regexp_js::{builtin_regexp_ctor, builtin_regexp_to_string};
    use crate::{Vm, VmConfig};
    use ibex_value::Value;

    let mut vm = Vm::new(VmConfig::default()).unwrap();
    let roots = ["^ab$", "i", "AB"].map(|s| {
        let p = vm.alloc_str(s).unwrap();
        vm.push_root(Value::from_string(p))
    });
    let pad = vm.alloc_str(&"x".repeat(8192)).unwrap();
    let saved = vm.push_root(Value::from_string(pad));
    vm.collect_major().unwrap();
    // Fill the cap with a fixed auxiliary charge. Only the old string can be reclaimed.
    if !keep_live {
        vm.pop_roots(saved);
    }
    vm.heap.charge_aux(vm.heap.max_heap_bytes - vm.heap.charged_bytes()).unwrap();
    vm.sync_state_from_heap();
    let before = vm.heap.major_gcs;
    let args = roots.map(|r| vm.root_at(r));
    let result = if ctor {
        builtin_regexp_ctor(&mut vm, &args[..2])
    } else {
        builtin_regexp_lit_test(&mut vm, &args)
    };
    if keep_live {
        assert!(result.is_err() && vm.memory_exhausted());
        return;
    }
    let root = vm.push_root(result.unwrap());
    assert_eq!(vm.heap.major_gcs, before + 1);
    let live = roots.map(|r| vm.root_at(r));
    assert!(args.iter().zip(live).all(|(&old, new)| old != new));
    let [pat, flags, _] = live.map(|v| v.as_ptr().unwrap().raw());
    assert!(vm.caches.regexp_ctor_cache.iter().any(|e| {
        (e.pat_str, e.flags_str, e.src_str, e.flags) == (pat, flags, pat, FLAG_I)
    }));
    assert_eq!(vm.kernel_aux_charged_bytes, vm.kernel_aux_bytes_estimate());
    let charged = vm.heap.charged_bytes();
    assert_eq!(builtin_regexp_lit_test(&mut vm, &live), Ok(Value::TRUE));
    assert_eq!(vm.heap.charged_bytes(), charged);
    let value = vm.root_at(root);
    if ctor {
        let text = builtin_regexp_to_string(&mut vm, value).unwrap();
        assert_eq!(vm.format_value(text), "/^ab$/i");
    } else {
        assert_eq!(value, Value::TRUE);
    }
}

#[test]
fn regexp_cache_pressure_constructor() {
    check_regexp_cache_pressure(true, false);
}

#[test]
fn regexp_cache_pressure_literal_test() {
    check_regexp_cache_pressure(false, false);
}

#[test]
fn regexp_cache_pressure_live_heap_still_stops() {
    check_regexp_cache_pressure(true, true);
}

#[test]
fn regexp_cache_pressure_fitting_program_reduces_inline_space() {
    use crate::{Vm, VmConfig};
    use ibex_value::Value;

    let mut vm = Vm::new(VmConfig::default()).unwrap();
    let roots = ["^ab$", "i", "AB"].map(|s| {
        let p = vm.alloc_str(s).unwrap();
        vm.push_root(Value::from_string(p))
    });
    vm.heap.charge_aux(vm.heap.max_heap_bytes - vm.heap.charged_bytes() - 8192).unwrap();
    vm.sync_state_from_heap();
    let before = vm.heap.major_gcs;
    let args = roots.map(|r| vm.root_at(r));
    assert_eq!(crate::iter_ops::builtin_regexp_lit_test(&mut vm, &args), Ok(Value::TRUE));
    assert_eq!(vm.heap.major_gcs, before);
    let remaining = vm.heap.max_heap_bytes - vm.heap.charged_bytes();
    assert!(remaining < 8192);
    assert!((vm.state.nursery_end - vm.state.nursery_ptr) as usize <= remaining);
}

#[test]
fn llp0035_required_literal_start_scan_and_budget_admission() {
    // 1. Bounded interior literal in BOTH AsciiDfa (capture-free) and NFA (with captures).
    let dfa_re = compile_regexp(r"[a-z][a-z]?[a-z]?[a-z]?://[a-z0-9./-]+", 0).unwrap();
    assert!(dfa_re.dfa.is_some(), "expected AsciiDfa tier");
    let lit = dfa_re.required_literal.as_ref().expect("expected RequiredLiteral");
    assert_eq!(&*lit.bytes, b"://");
    assert_eq!((lit.min_off, lit.max_off), (1, 4));

    // Also test a pure NFA bounded interior literal (with captures + `{1,8}` + `\S+`).
    let nfa_re = compile_regexp(r"([a-z]{1,8})://(\S+)", 0).unwrap();
    assert!(nfa_re.dfa.is_none(), "captures force NFA tier");
    let lit_nfa = nfa_re.required_literal.as_ref().expect("expected RequiredLiteral");
    assert_eq!(&*lit_nfa.bytes, b"://");
    assert_eq!((lit_nfa.min_off, lit_nfa.max_off), (1, 8));

    // Unanchored AsciiDfa with small_start_bytes (`[a-c][0-9]+` -> 'a','b','c').
    let dfa_ssb = compile_regexp(r"[a-c][0-9]+", 0).unwrap();
    assert!(dfa_ssb.dfa.is_some(), "expected AsciiDfa tier");
    assert_eq!(dfa_ssb.small_start_bytes.count, 3);
    let m_ssb = dfa_ssb.exec_at(RegExpInput::Latin1(b"zzzzzz b42 tail"), 0).unwrap().unwrap();
    assert_eq!((m_ssb.start, m_ssb.end), (7, 10));

    // Multiple false-start `://` (preceded by non-[a-z]) before a real URL.
    let hay = format!("{}123://nope {} http://ibex.dev/ok tail", "x".repeat(500), "y".repeat(500));
    let m_dfa = dfa_re.exec_at(RegExpInput::Latin1(hay.as_bytes()), 0).unwrap().unwrap();
    assert_eq!(&hay[m_dfa.start..m_dfa.end], "http://ibex.dev/ok");
    let m_nfa = nfa_re.exec_at(RegExpInput::Latin1(hay.as_bytes()), 0).unwrap().unwrap();
    assert_eq!((m_nfa.start, m_nfa.end), (m_dfa.start, m_dfa.end));
    assert_eq!(&hay[m_nfa.captures[1].unwrap().0..m_nfa.captures[1].unwrap().1], "http");

    // UTF-16 haystack on NFA interior-literal regex must still match cleanly.
    let u16_str = "日本語 https://ibex.dev/u16 end";
    let u16_raw: Vec<u8> = u16_str.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
    let m_u16 = nfa_re.exec_at(RegExpInput::Utf16(&u16_raw), 0).unwrap().unwrap();
    assert_eq!((m_u16.start, m_u16.end), (4, 24));

    // Sticky /y and anchored ^ must NOT jump pos past start_index.
    let sticky_re = compile_regexp(r"[a-z]{1,8}://\S+", FLAG_Y).unwrap();
    assert!(sticky_re.exec_at(RegExpInput::Latin1(b"  https://a.b"), 0).unwrap().is_none());
    let ms = sticky_re.exec_at(RegExpInput::Latin1(b"  https://a.b"), 2).unwrap().unwrap();
    assert_eq!((ms.start, ms.end), (2, 13));

    // /i non-alphabetic interior literal (`://`) still extracted and matches uppercase scheme.
    let icase_re = compile_regexp(r"[a-z]{1,8}://\S+", FLAG_I).unwrap();
    assert_eq!(&*icase_re.required_literal.as_ref().unwrap().bytes, b"://");
    let mi = icase_re.exec_at(RegExpInput::Latin1(b"xxx HTTPS://EXAMPLE.COM"), 0).unwrap().unwrap();
    assert_eq!((mi.start, mi.end), (4, 23));

    // Pre-search fuel admission: tiny step_budget on a 1 MiB haystack MUST return BudgetExceeded!
    let big = vec![b'z'; 1024 * 1024];
    let (res_dfa, _) = dfa_re.exec_at_budgeted(RegExpInput::Latin1(&big), 0, 2);
    assert!(matches!(res_dfa, Err(RegExpError::BudgetExceeded)), "DFA must enforce pre-search fuel");
    let (res_nfa, _) = nfa_re.exec_at_budgeted(RegExpInput::Latin1(&big), 0, 2);
    assert!(matches!(res_nfa, Err(RegExpError::BudgetExceeded)), "NFA must enforce pre-search fuel");

    // 1/2/3-byte SIMD start scan including non-ASCII Latin-1 bytes never falsely skipped.
    let html_re = compile_regexp(r"[<>&]", 0).unwrap();
    let m_h = html_re.exec_at(RegExpInput::Latin1(b"hello world & more"), 0).unwrap().unwrap();
    assert_eq!((m_h.start, m_h.end), (12, 13));
    let neg_re = compile_regexp(r"[^a-z0-9 ]", 0).unwrap();
    assert_eq!(neg_re.small_start_bytes.count, 0, "negated class bails on non-ASCII");
    let latin1_non_ascii = [b'a', b'b', 0xE9, b'c'];
    let m_na = neg_re.exec_at(RegExpInput::Latin1(&latin1_non_ascii), 0).unwrap().unwrap();
    assert_eq!((m_na.start, m_na.end), (2, 3));
}

#[test]
fn llp0035_exact_ecma262_canonicalize_i_and_iu() {
    fn test_re(pat: &str, flags: u32, input: &str) -> bool {
        let re = compile_regexp(pat, flags).unwrap_or_else(|e| panic!("compile /{pat}/: {e}"));
        if input.chars().all(|c| (c as u32) < 256) {
            let l1: Vec<u8> = input.chars().map(|c| c as u8).collect();
            let r_l1 = re.exec_at(RegExpInput::Latin1(&l1), 0).unwrap().is_some();
            let u16: Vec<u8> = input.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
            let r_u16 = re.exec_at(RegExpInput::Utf16(&u16), 0).unwrap().is_some();
            assert_eq!(r_l1, r_u16, "Latin-1 vs UTF-16 mismatch for /{pat}/ flags={flags} on {input:?}");
            r_l1
        } else {
            let u16: Vec<u8> = input.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
            re.exec_at(RegExpInput::Utf16(&u16), 0).unwrap().is_some()
        }
    }

    // Verified directly against Node/V8 ground truth:
    let pairs: &[(&str, &str, bool, bool)] = &[
        ("\u{1F80}", "\u{1F88}", false, true), // full toUppercase is 2 chars -> /i false, /iu true
        ("\u{017F}", "s", false, true),        // long s -> /i false (>=0x80 -> <0x80 blocked), /iu true
        ("\u{0131}", "i", false, false),       // dotless i -> neither /i nor /iu
        ("\u{00B5}", "\u{039C}", true, true),  // micro sign <-> Greek Mu
        ("\u{03C2}", "\u{03C3}", true, true),  // final sigma <-> sigma
        ("\u{212A}", "k", false, true),        // Kelvin sign
        ("\u{01C5}", "\u{01C4}", true, true),  // Dz titlecase <-> DZ
        ("\u{01C5}", "\u{01C6}", true, true),  // Dz titlecase <-> dz
        ("\u{1FBE}", "\u{0399}", true, true),  // prosgegrammeni <-> Iota
        ("\u{1FD3}", "\u{0390}", false, true),
        ("\u{FB05}", "\u{FB06}", false, true),
    ];
    for &(a, b, exp_i, exp_iu) in pairs {
        assert_eq!(test_re(a, FLAG_I, b), exp_i, "lit /i {a:?} vs {b:?}");
        assert_eq!(test_re(a, FLAG_I | FLAG_U, b), exp_iu, "lit /iu {a:?} vs {b:?}");
        let cls = format!("[{a}]");
        assert_eq!(test_re(&cls, FLAG_I, b), exp_i, "cls /i {cls:?} vs {b:?}");
        assert_eq!(test_re(&cls, FLAG_I | FLAG_U, b), exp_iu, "cls /iu {cls:?} vs {b:?}");
    }

    // Wide plain-/i ranges MUST preserve all identity code points (CJK, BMP wide range, non-monotonic range).
    assert!(test_re(r"[\u4E00-\u9FFF]", FLAG_I, "\u{4E2D}"));
    assert!(test_re(r"[\u0100-\uFFFF]", FLAG_I, "\u{2603}"));
    assert!(!test_re(r"[\u0100-\uFFFF]", FLAG_I, "a"));
    assert!(test_re(r"[\u00C0-\u017F]", FLAG_I, "\u{00E9}"));
    assert!(!test_re(r"[\u00C0-\u017F]", FLAG_I, "s"));
    assert!(test_re(r"[\u00C0-\u017F]", FLAG_I | FLAG_U, "s")); // U+017F folds to 's' under /iu!

    // /iu \w, \W, \b, \p{Lu} (Astra Pass 2 findings verified against Node):
    assert!(test_re(r"[\w]", FLAG_I | FLAG_U, "\u{017F}"));
    assert!(test_re(r"\w", FLAG_I | FLAG_U, "\u{212A}"));
    assert!(!test_re(r"\W", FLAG_I | FLAG_U, "\u{017F}"));
    assert!(!test_re(r"[\w]", FLAG_I, "\u{017F}"));
    assert!(test_re(r"\bk\b", FLAG_I | FLAG_U, "\u{212A}"));
    assert!(!test_re(r"\p{Lu}", FLAG_I | FLAG_U, "\u{0131}"));
    assert!(test_re(r"\p{Lu}", FLAG_I | FLAG_U, "a"));
    assert!(test_re(r"\P{Lu}", FLAG_I | FLAG_U, "a")); // complement before fold: 'a' is not Lu!

    // Astral Deseret (U+10400 <-> U+10428) and Adlam (U+1E900 <-> U+1E922) in class + backref under /iu!
    assert!(test_re("[\u{10400}]", FLAG_I | FLAG_U, "\u{10428}"));
    assert!(test_re("[\u{10400}-\u{10410}]", FLAG_I | FLAG_U, "\u{10430}"));
    assert!(test_re("[\u{1E900}]", FLAG_I | FLAG_U, "\u{1E922}"));
    assert!(test_re(r"(\u{10400})\1", FLAG_I | FLAG_U, "\u{10400}\u{10428}"));
    assert!(!test_re(r"(\u{10400})\1", FLAG_U, "\u{10400}\u{10428}"));
}

#[test]
fn bounded_regexp_split_returns_whole_results_or_declines_before_allocation() {
    use core::mem::MaybeUninit;

    let scan = |pattern: &str, flags: u32, input: &[u8]| {
        let re = compile_regexp(pattern, flags).unwrap();
        let mut starts = [MaybeUninit::new(u32::MAX); 64];
        let mut lens = starts;
        let count = crate::regexp_dfa::split_into_offsets(&re, input, &mut starts, &mut lens);
        (0..count as usize)
            .map(|i| {
                // SAFETY: the test initialized every slot with a sentinel.
                let (start, len) = unsafe { (starts[i].assume_init(), lens[i].assume_init()) };
                let start = start as usize;
                input[start..start + len as usize].to_vec()
            })
            .collect::<Vec<_>>()
    };

    let fields = scan("([,;])", FLAG_G, b"x;,yz;");
    assert_eq!(fields, ["x", ";", "", ",", "yz", ";", ""].map(|s| s.as_bytes()));
    assert_eq!(scan(",", 0, &[b','; 63]).len(), 64);
    assert!(scan(",", 0, &[b','; 64]).is_empty());
    assert_eq!(scan("([,;])", 0, &[b';'; 31]).len(), 63);
    assert!(scan("([,;])", 0, &[b';'; 32]).is_empty());
    assert_eq!(scan(",", 0, b"a,\xff"), [b"a", b"\xff"]);
    for (pattern, flags) in [
        ("a*", 0),
        ("(?<sep>,)", 0),
        ("(,)(;)", 0),
        (",", FLAG_Y),
        ("(?=,)", 0),
    ] {
        assert!(scan(pattern, flags, b"x,;z").is_empty(), "{pattern}");
    }
}

#[test]
fn read_trials_preserve_wide_captures_last_index_and_overrides() {
    use crate::{Vm, VmConfig};
    let bytes = ibex_compile::compile_source(
        r#"
        const s = "a界", rx = /^(a)(?=.+$)(.+)$/, sticky = /(.)(.)/y;
        function match(r, t) { return t.match(r); }
        function test(r, t) { return r.test(t); }
        let sum = 0;
        for (let i = 0; i < 60; ++i) {
            const a = match(rx, s);
            if (a[1] !== "a" || a[2] !== "界" || a.index !== 0 || a.input !== s) throw "capture";
            a[2] = "mutated";
            if (!test(rx, s) || !test(sticky, s) || sticky.lastIndex !== 2) throw "hit";
            if (test(sticky, s) || sticky.lastIndex !== 0) throw "miss";
            ++sum;
        }
        rx.exec = () => { ++sum; return null; };
        if (test(rx, s) || match(rx, s) !== null) throw "override";
        globalThis.result = sum;
        "#,
        &Default::default(),
    ).unwrap();
    let run = |fuel_budget, poll| {
        let mut vm = Vm::new(VmConfig { lockdown: false, fuel_budget, ..Default::default() }).unwrap();
        vm.heap.gc_stress = false;
        vm.state.gc_stress = 0;
        if poll {
            vm.set_preempt_check(Some(Box::new(|| false)));
        }
        thread_local! { static HITS: std::cell::Cell<u8> = const { std::cell::Cell::new(0) }; }
        HITS.set(0);
        vm.regexp_trial.as_mut().unwrap().read = |vm, rx, text, test| {
            let result = crate::regexp_trial::read(vm, rx, text, test);
            if result.is_some() {
                HITS.set(HITS.get() | (1 << u8::from(test)));
            }
            result
        };
        vm.run_module(bytes.clone()).unwrap();
        assert_eq!(vm.get_global("result").as_f64(), Some(62.0));
        assert_eq!(HITS.get(), if fuel_budget == u64::MAX && !poll { 3 } else { 0 });
        vm.fuel_spent()
    };
    let regular = run(100_000, false);
    assert_eq!(regular, run(u64::MAX, true));
    assert_eq!(regular, run(u64::MAX, false));
}

#[test]
fn nonglobal_match_and_replace_coerce_last_index_before_matching() {
    let bytes = ibex_compile::compile_source(
        r#"
        function keyOf(dict) { return k => dict[k]; }
        const get = keyOf({ a:"A", b:"B" });
        const r = /[ab]/;
        let seen = 0;
        const read = { valueOf() { ++seen; return 0; } };
        r.lastIndex = read;
        if ("ab".replace(r, get) !== "Ab" || seen !== 1) throw "project";
        if ("ab".replace(r, "c") !== "cb" || seen !== 2) throw "literal";
        if ("z".match(r) !== null || seen !== 3) throw "match miss";
        if ("z".replace(r, get) !== "z" || seen !== 4) throw "replace miss";
        if (r.lastIndex !== read) throw "changed";
        r.lastIndex = { valueOf() { throw 42; } };
        try { "ab".replace(r, get); throw "miss"; } catch (e) { if (e !== 42) throw e; }
        try { "z".match(r); throw "miss"; } catch (e) { if (e !== 42) throw e; }
        for (const x of [3, -1.5, "2", "text"]) {
            r.lastIndex = x;
            if ("ab".replace(r, get) !== "Ab" || r.lastIndex !== x) throw "cursor";
            if ("ab".match(r)[0] !== "a" || r.lastIndex !== x) throw "start";
        }
        const g = /[ab]/g;
        g.lastIndex = read;
        if ("ab".replace(g, get) !== "AB" || seen !== 4 || g.lastIndex !== 0) throw "global";
        globalThis.ok = 1;
        "#,
        &Default::default(),
    ).unwrap();
    for fuel_budget in [u64::MAX, 100_000] {
        let mut vm = crate::Vm::new(crate::VmConfig {
            lockdown: false,
            fuel_budget,
            ..Default::default()
        }).unwrap();
        vm.run_module(bytes.clone()).unwrap();
        assert_eq!(vm.get_global("ok").as_f64(), Some(1.0));
    }
}
