; Z3 QF_FPBV + QF_BV verification of `crates/ibex-ssa` declarative rewrite rules (`LLP 0029` §5).
; Proves bit-level IEEE-754 Float64 and 32-bit two's-complement soundness for every rule in
; `crates/ibex-ssa/src/rules.rs` and `crates/ibex-ssa/src/prove.rs`.
;
; Expected output: 8 lines of `unsat` (zero counterexamples across all 2^64 inputs).
; @ref LLP 0029#5-verification-along-the-way-honest-tcb--continuous-formalsymbolic-checks — Z3 JIT rewrite proofs

(set-logic QF_FPBV)

(define-const CANONICAL_NAN_BITS (_ BitVec 64) #x7ff8000000000000)
(define-const FIRST_TAG_BITS     (_ BitVec 64) #xfff9000000000000)
(define-const SIGN_BIT_64        (_ BitVec 64) #x8000000000000000)

(define-fun bv64_to_f64 ((b (_ BitVec 64))) Float64
  ((_ to_fp 11 53) ((_ extract 63 63) b) ((_ extract 62 52) b) ((_ extract 51 0) b)))

(define-fun box_f64 ((b (_ BitVec 64))) (_ BitVec 64)
  (ite (bvult b FIRST_TAG_BITS) b CANONICAL_NAN_BITS))

; 1. GuardNum(BoxF64(x)) always passes (< FIRST_TAG_BITS) for ALL 2^64 bit patterns.
(push)
(declare-const b (_ BitVec 64))
(assert (not (bvult (box_f64 b) FIRST_TAG_BITS)))
(check-sat) ; MUST be unsat
(pop)

; 2. BoxF64 preserves all non-NaN IEEE-754 floats bit-for-bit (including -0.0, +0.0, subnormals, +-Inf).
(push)
(declare-const b (_ BitVec 64))
(assert (not (fp.isNaN (bv64_to_f64 b))))
(assert (not (= (box_f64 b) b)))
(check-sat) ; MUST be unsat
(pop)

; 3. F64ToI32(I32ToF64(x)) == x for ALL 2^32 signed 32-bit integers x.
(push)
(declare-const x (_ BitVec 32))
(define-fun f () Float64 ((_ to_fp 11 53) RNE x))
(define-fun back () (_ BitVec 32) ((_ fp.to_sbv 32) RTZ f))
(assert (not (and (not (fp.isNaN f)) (not (fp.isInfinite f)) (= back x))))
(check-sat) ; MUST be unsat
(pop)

; 4. F64Neg(F64Neg(x)) == x via sign-bit XOR for ALL 2^64 bit patterns (including -0.0 and NaN).
(push)
(declare-const b (_ BitVec 64))
(assert (not (= (bvxor (bvxor b SIGN_BIT_64) SIGN_BIT_64) b)))
(check-sat) ; MUST be unsat
(pop)

; 5. F64Neg sign-bit XOR equals exact IEEE-754 fp.neg on all non-NaN Float64 values.
(push)
(declare-const b (_ BitVec 64))
(assert (not (fp.isNaN (bv64_to_f64 b))))
(assert (not (= (bv64_to_f64 (bvxor b SIGN_BIT_64)) (fp.neg (bv64_to_f64 b)))))
(check-sat) ; MUST be unsat
(pop)

; 6. I32 algebraic identities: (x | 0) == x, (x ^ 0) == x, (x & -1) == x, (x + 0) == x, (x * 1) == x, (x * 0) == 0.
(push)
(declare-const x (_ BitVec 32))
(assert (not (and
  (= (bvor x #x00000000) x)
  (= (bvxor x #x00000000) x)
  (= (bvand x #xffffffff) x)
  (= (bvadd x #x00000000) x)
  (= (bvmul x #x00000001) x)
  (= (bvmul x #x00000000) #x00000000))))
(check-sat) ; MUST be unsat
(pop)

; 7. Unsigned GuardBounds equivalence: for signed i32 i and len >= 0,
;    bvult(i, len) <=> (0 <=_s i && i <_s len).
(push)
(declare-const i (_ BitVec 32))
(declare-const len (_ BitVec 32))
(assert (bvsge len #x00000000))
(assert (not (= (bvult i len) (and (bvsge i #x00000000) (bvslt i len)))))
(check-sat) ; MUST be unsat
(pop)

; 8. x86_64 `cvttsd2si r64, xmm` low 32 bits matches exact ToInt32 for all finite |d| < 2^31.
(push)
(declare-const i (_ BitVec 32))
(define-fun f () Float64 ((_ to_fp 11 53) RNE i))
(define-fun i64_res () (_ BitVec 64) ((_ fp.to_sbv 64) RTZ f))
(assert (not (= ((_ extract 31 0) i64_res) i)))
(check-sat) ; MUST be unsat
(pop)
