//! @ref LLP 0032.003#2.2 — strict equality and truth tests on live tagged values.
use super::*;

fn enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var_os("IBEX_JIT_NO_ARM_TAG_TESTS").is_none())
}

// @ref LLP 0001#3.1 — the two tags requiring a payload comparison
// occupy exactly one prefix. All other non-numbers compare by identity.
fn string_or_bigint(a: &mut Arm64Asm<'_>) {
    const {
        assert!(VAL_PTAG_MASK == 0xffff << 48);
        assert!(VAL_PTAG_STRING == 0xfffc << 48);
        assert!(VAL_PTAG_BIGINT == 0xfffd << 48);
    }
    a.lsr_x_imm(X_SCR0, 1, 49);
    a.mov_imm64(X_SCR1, VAL_PTAG_STRING >> 49);
    a.cmp_x(X_SCR0, X_SCR1);
}

impl Arm64Emitter<'_> {
    // @ref LLP 0032.003#2.1 — coercion resumes at the comparison after the read.
    pub(super) fn object_eq(&mut self, dst: ValId, lhs: ValId, rhs: ValId, neq: bool, deopt: u32) {
        #[cfg(all(test, target_os = "macos"))]
        if self.hir.repeated_methods {
            REPEATED.set(true);
        }
        let miss = self.alloc_deopt_stub(deopt);
        let compare = self.buf.new_label();
        self.load_gp(X_SCR0, lhs);
        self.load_gp(X_SCR1, rhs);
        let mut a = Arm64Asm::new(&mut self.buf);
        const { assert!(VAL_PTAG_MASK == 0xffff << 48) }
        a.mov_imm64(X_SCR3, VAL_PTAG_OBJECT >> 48);
        a.lsr_x_imm(X_SCR2, X_SCR0, 48);
        a.cmp_w(X_SCR2, X_SCR3);
        a.b_cond(ArmCond::Ne, miss);
        a.lsr_x_imm(X_SCR2, X_SCR1, 48);
        a.cmp_w(X_SCR2, X_SCR3);
        a.b_cond(ArmCond::Eq, compare);
        a.mov_imm64(X_SCR2, VAL_ETAG_NULL);
        a.cmp_x(X_SCR1, X_SCR2);
        a.b_cond(ArmCond::Eq, compare);
        a.mov_imm64(X_SCR2, VAL_ETAG_UNDEFINED);
        a.cmp_x(X_SCR1, X_SCR2);
        a.b_cond(ArmCond::Ne, miss);
        a.buf.bind(compare);
        a.cmp_x(X_SCR0, X_SCR1);
        a.cset_w(X_SCR0, if neq { ArmCond::Ne } else { ArmCond::Eq });
        self.store_gp(dst, X_SCR0);
    }

    // Both operands are live in x1 and x2 until the helper call.
    pub(super) fn direct_eq(&mut self, lhs: ValId, rhs: ValId, negate: bool) -> bool {
        let ops = [&self.hir.inst(lhs).op, &self.hir.inst(rhs).op];
        let mut a = Arm64Asm::new(&mut self.buf);
        if ops.iter().any(|op| {
            matches!(
                op,
                HirOp::BoxBool(_)
                    | HirOp::ConstTagged(
                        VAL_ETAG_NULL
                            | VAL_ETAG_UNDEFINED
                            | VAL_ETAG_EMPTY
                            | VAL_ETAG_FALSE
                            | VAL_ETAG_TRUE
                    )
            )
        }) {
            a.cmp_x(1, 2);
            #[cfg(test)]
            EQ_EMITTED.set(EQ_EMITTED.get() | 1);
        } else if ops.iter().any(|op| matches!(op, HirOp::BoxF64(_))) {
            compare_numbers(&mut a);
            #[cfg(test)]
            EQ_EMITTED.set(EQ_EMITTED.get() | 2);
        } else if enabled() {
            // A raw match alone would equate NaNs and miss opposite signed zeros.
            let number = a.buf.new_label();
            let done = a.buf.new_label();
            a.mov_imm64(X_SCR0, VAL_FIRST_TAG_BITS);
            a.cmp_x(1, X_SCR0);
            a.b_cond(ArmCond::Cc, number);
            a.cmp_x(1, 2);
            a.b_cond(ArmCond::Eq, done);
            string_or_bigint(&mut a);
            a.b_cond(ArmCond::Ne, done);
            // @ref LLP 0001#3.3 — all strings have a UTF-16 length in the
            // header. Equal lengths and BigInts still need a content check.
            if self.iterators {
                let slow = a.buf.new_label();
                a.cmp_pointer_tag(1, X_SCR0, VAL_PTAG_STRING);
                a.b_cond(ArmCond::Ne, slow);
                a.cmp_pointer_tag(2, X_SCR1, VAL_PTAG_STRING);
                a.b_cond(ArmCond::Ne, done);
                a.add_x_uxtw(X_SCR0, X_CAGE, 1);
                a.add_x_uxtw(X_SCR1, X_CAGE, 2);
                a.ldr_w(X_SCR0, X_SCR0, 4);
                a.ldr_w(X_SCR1, X_SCR1, 4);
                a.cmp_w(X_SCR0, X_SCR1);
                a.b_cond(ArmCond::Ne, done);
                a.buf.bind(slow);
            }
            a.mov_x(0, X_VM);
            self.emit_call_helper(JitHelperId::SlowStrictEq);
            let mut a = Arm64Asm::new(&mut self.buf);
            a.cmp_w_imm(0, 1);
            a.b(done);
            a.buf.bind(number);
            compare_numbers(&mut a);
            a.buf.bind(done);
        } else {
            return false;
        }
        let mut a = Arm64Asm::new(&mut self.buf);
        a.cset_w(0, if negate { ArmCond::Ne } else { ArmCond::Eq });
        true
    }

    pub(super) fn direct_truth(&mut self) -> bool {
        if !enabled() {
            return false;
        }
        // Excluding numbers, strings and BigInts leaves Empty, undefined,
        // null and false on one side of the tag boundary, all truthy values above.
        const {
            assert!(VAL_FIRST_TAG_BITS == VAL_ETAG_EMPTY);
            assert!(VAL_ETAG_EMPTY < VAL_ETAG_UNDEFINED && VAL_ETAG_UNDEFINED < VAL_ETAG_NULL);
            assert!(VAL_ETAG_NULL < VAL_ETAG_FALSE && VAL_ETAG_FALSE < VAL_ETAG_TRUE);
            assert!(VAL_ETAG_TRUE < VAL_ETAG_SYMBOL && VAL_ETAG_TRUE < VAL_PTAG_OBJECT);
        }
        let mut a = Arm64Asm::new(&mut self.buf);
        let slow = a.buf.new_label();
        let done = a.buf.new_label();
        a.mov_imm64(X_SCR0, VAL_FIRST_TAG_BITS);
        a.cmp_x(1, X_SCR0);
        a.b_cond(ArmCond::Cc, slow);
        string_or_bigint(&mut a);
        a.b_cond(ArmCond::Eq, slow);
        a.mov_imm64(X_SCR0, VAL_ETAG_FALSE);
        a.cmp_x(1, X_SCR0);
        a.cset_w(0, ArmCond::Hi);
        a.buf.bind(done);
        a.buf.set_section(Section::Far);
        a.buf.bind(slow);
        a.mov_x(0, X_VM);
        self.emit_call_helper(JitHelperId::SlowToBool);
        Arm64Asm::new(&mut self.buf).b(done);
        self.buf.set_section(Section::Hot);
        true
    }
}

// With one known number FCMP also rejects every tag, since each is a NaN.
fn compare_numbers(a: &mut Arm64Asm<'_>) {
    a.fmov_d_x(D_SCR0, 1);
    a.fmov_d_x(D_SCR1, 2);
    a.fcmp_d(D_SCR0, D_SCR1);
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn comparing_cold_fields_preserves_left_to_right_effects() {
    use super::packed::tests::run;
    let src = r#"
      function Link(key,tail){this.key=key;this.tail=tail;}
      var calls=0, reads=0;
      function same(x,y){calls++;return x===y;}
      function match(a,b){
        if(!(a instanceof Link)) return same(a,b);
        if(!(b instanceof Link)) return false;
        while(a!==null && b!==null){
          if(!same(a.key,b.key)) return false;
          a=a.tail; b=b.tail;
        }
        return a===b;
      }
      var x=new Link(1,new Link(2,null)),y=new Link(1,new Link(2,null));
      for(var i=0;i<32;i++) print(match(x,i),match(i,i),calls);
      for(var j=0;j<32;j++) print(match(x,y),calls);
      Object.defineProperty(x,"key",{get:function(){++reads;return 1;}});
      Object.defineProperty(y,"key",{get:function(){throw reads;}});
      try{match(x,y);}catch(e){print(e,reads,calls);}
    "#;
    for step in [1, 13, 19, 67, u64::MAX] {
        assert_eq!(run(src, step, false), run(src, step, true), "step {step}");
    }
}

#[cfg(all(test, target_os = "macos"))]
thread_local! {
    static REPEATED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(target_os = "macos")]
#[test]
fn guarded_readers_compare_updated_fields_once() {
    use super::packed::tests::run;

    let src = r#"
        var config={active:{}}, calls=0, coercions=0;
        function Job() { this.key=config.active; this.value=0 }
        Job.prototype.start=function(n){ calls++; this.value=n };
        Job.prototype.ready=function(){ return this.value % 2 };
        Job.prototype.adjust=function(n){ calls++; this.value=n+1 };
        Job.prototype.read=function(){ return this.value };
        Job.prototype.run=function(n){
            this.start(n);
            if (!this.ready()) return this.key==config.active;
            this.adjust(n);
            return this.read();
        };
        var job=new Job(), sum=0;
        for(var i=0;i<60;i++) sum+=job.run(i);
        job.key={};
        print(sum,job.run(20),calls);
        config.active={valueOf(){coercions++;return 7}};
        job.key=7;
        print(job.run(22),coercions,calls);
        Job.prototype.adjust=function(n){ calls++; this.value=n-1 };
        print(job.run(23),coercions,calls);
    "#;
    REPEATED.set(false);
    for step in [7, 19, u64::MAX] {
        let expected = run(src, step, false);
        assert!(expected.0.contains("true 1 92"), "{expected:?}");
        assert_eq!(run(src, step, true), expected, "step {step}");
    }
    if std::env::var_os("IBEX_JIT_NO_REPEATED_METHOD").is_none()
        && std::env::var_os("IBEX_GC_STRESS").is_none()
    {
        assert!(REPEATED.get());
    }
}
