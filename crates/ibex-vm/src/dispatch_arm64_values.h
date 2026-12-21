#ifdef IBEX_FAST_NUMERIC_STEPS
/* @ref LLP 0030.002#4 — a shape cannot prove absence. The caller has
 * checked the live epoch. Publish each value and leave backedges alone. */
IBEX_ALWAYS_INLINE const uint8_t *finish_missing_field(const uint8_t *ip, uint64_t *regs) {
    uint8_t dst = ip[1];
    regs[dst] = ETAG_UNDEFINED;
    const uint8_t *next = ip + OP_LEN_GET_BY_ID8;
    if (*next == OP_MOV && next[2] == dst) {
        regs[next[1]] = ETAG_UNDEFINED;
        next += OP_LEN_MOV;
    }
    if (*next == OP_JNULLISH8 && next[1] == dst && (int8_t)next[2] > 0) {
        next += next[2];
        if (*next == OP_MOV) {
            regs[next[1]] = regs[next[2]];
            next += OP_LEN_MOV;
        }
    }
    return next;
}
#endif

/* @ref LLP 0001#3.4 — ARM64 cases in the same verified computed-goto
 * interpreter. Clang allocates every GPR and resolves every C target.
 * Normal dispatch resumes through jt. A miss retains all C inputs.
 * Consume asm-goto outputs only on fallthrough. No helper calls, GC,
 * charging, or writes to interpreter state on a miss. */
#if defined(__clang__) && defined(__aarch64__) && defined(IBEX_FAST_NUMERIC_STEPS) && \
    !defined(IBEX_JIT) && !defined(IBEX_PORTABLE_SWITCH) && !defined(__AARCH64EB__)
# if __has_extension(gnu_asm_goto_with_outputs_full)
#  define IBEX_ARM64_DISPATCH 1
# endif
#endif

#ifdef IBEX_ARM64_DISPATCH
_Static_assert(ETAG_UNDEFINED == UINT64_C(0xfff9800000000000) &&
               ETAG_NULL == UINT64_C(0xfffa000000000000) &&
               ETAG_FALSE == UINT64_C(0xfffa800000000000) &&
               ETAG_TRUE == (ETAG_FALSE | 1u) &&
               PTAG_STRING == UINT64_C(0xfffc000000000000) &&
               PTAG_OBJECT == UINT64_C(0xfffe000000000000), "ARM64 value tags");
_Static_assert(OP_JSTRICT_NEQ8 == OP_JSTRICT_EQ8 + 1 && !(OP_JSTRICT_EQ8 & 1u),
               "paired strict comparisons");

/* A short read/compute/write sequence can issue the next opcode load
 * in parallel with the store and keeps one indirect branch per case. */
#define A64_TMP(name_) [name_] "=&r"(name_)
#define A64_STATE [pc] "r"(ip), [r] "r"(regs), A64_TABLE
#define A64_DST "ldrb %w[dst], [%x[pc], #1]\n\t"
#ifdef IBEX_WANT_DIRECT_DISPATCH
/* @ref LLP 0001#3.4 — the direct entry biases the table by minus eight
 * times the code address. Recover a word only at a verified PC. Dispatch
 * mode is an immediate input. The assembler emits exactly one sequence. */
#define IBEX_DIRECT_DISPATCH 1
typedef struct {
    uintptr_t base;
    int direct;
} Arm64Table;
IBEX_ALWAYS_INLINE uintptr_t *dispatch_words(Arm64Table jt, const uint8_t *pc) {
    return (uintptr_t *)(jt.base + (uintptr_t)pc * sizeof(uintptr_t));
}
#define A64_TABLE [table] "r"(jt.base), [direct] "i"(jt.direct)
#define A64_ROUTE(direct_, ordinary_) \
    ".if %c[direct]\n\t" direct_ ".else\n\t" ordinary_ ".endif\n\t"
#else
typedef void *const *Arm64Table;
#define A64_TABLE [table] "r"(jt)
#define A64_ROUTE(direct_, ordinary_) ordinary_
#endif
#define A64_TARGET "ldr %x[next], [%x[table], %w[op], uxtw #3]\n\t"
#define A64_NEXT A64_ROUTE( \
    "add %x[op], %x[pc], #%c[len]\n\t" \
    "ldr %x[next], [%x[table], %x[op], lsl #3]\n\t", \
    "ldrb %w[op], [%x[pc], #%c[len]]\n\t" A64_TARGET)
#define A64_STORE_X "str %x[a], [%x[r], %x[dst], lsl #3]\n\t"
#define A64_STORE_D "str d0, [%x[r], %x[dst], lsl #3]\n\t"
#define A64_TWO \
    "ldrb %w[a], [%x[pc], #2]\n\t" \
    "ldrb %w[b], [%x[pc], #3]\n\t" \
    "ldr d0, [%x[r], %x[a], lsl #3]\n\t" \
    "ldr d1, [%x[r], %x[b], lsl #3]\n\t"
#define A64_IMM \
    "ldrb %w[a], [%x[pc], #2]\n\t" \
    "ldrsb %w[b], [%x[pc], #3]\n\t" \
    "ldr d0, [%x[r], %x[a], lsl #3]\n\t" \
    "scvtf d1, %w[b]\n\t"
/* All tagged inputs are NaNs. Ordered results prove the numeric path,
 * including infinities and both zero signs. Replay every NaN in C. */
#define A64_ORDERED \
    "fcmp d0, d0\n\t" \
    "b.vs %l[miss]\n\t" A64_NEXT A64_STORE_D
#define A64_FALSE \
    "mov %x[a], #0x800000000000\n\t" \
    "movk %x[a], #0xfffa, lsl #48\n\t"
/* Narrow the truncated signed-64 result to the low word only while
 * abs(x) < 2^63. ARM register shifts consume the low five count bits. */
#define A64_INT_B \
    "ldrb %w[b], [%x[pc], #3]\n\t" \
    "ldr %x[b], [%x[r], %x[b], lsl #3]\n\t" \
    "fmov d1, %x[b]\n\t" \
    "cmp %x[op], %x[b], lsl #1\n\t" \
    "fcvtzs %x[b], d1\n\t" \
    "b.ls %l[miss]\n\t"
#define A64_INT_I8 "ldrsb %w[b], [%x[pc], #3]\n\t"
#define A64_INT_U16 "ldrh %w[b], [%x[pc], #3]\n\t"
#define A64_INT_A \
    "ldrb %w[a], [%x[pc], #2]\n\t" A64_DST \
    "ldr %x[a], [%x[r], %x[a], lsl #3]\n\t" \
    "fmov d0, %x[a]\n\t" \
    "movz %x[op], #0x87c0, lsl #48\n\t" \
    "cmp %x[op], %x[a], lsl #1\n\t" \
    "fcvtzs %x[a], d0\n\t" \
    "b.ls %l[miss]\n\t"

typedef struct {
    const uint8_t *ip;
    void *target;
    int ready;
} Arm64Step;

#define A64_NUM_OUTPUTS A64_TMP(next), A64_TMP(a), A64_TMP(b), A64_TMP(dst), A64_TMP(op)
#define A64_NUM_CLOBBERS "v0", "v1", "cc", "memory"

IBEX_ALWAYS_INLINE Arm64Step arm64_numeric(
    uint8_t operation, const uint8_t *ip, uint64_t *regs, Arm64Table jt
) {
    void *next;
    uint64_t a, b, dst, op;
    switch (operation) {
    case OP_ADD:
        __asm__ volatile goto(A64_TWO "fadd d0, d0, d1\n\t" A64_DST A64_ORDERED
            : A64_NUM_OUTPUTS : A64_STATE, [len] "i"(OP_LEN_ADD) : A64_NUM_CLOBBERS : miss);
        return (Arm64Step){ ip + OP_LEN_ADD, next, 1 };
    case OP_ADD_N:
        __asm__ volatile goto(A64_TWO "fadd d0, d0, d1\n\t" A64_DST A64_ORDERED
            : A64_NUM_OUTPUTS : A64_STATE, [len] "i"(OP_LEN_ADD_N) : A64_NUM_CLOBBERS : miss);
        return (Arm64Step){ ip + OP_LEN_ADD_N, next, 1 };
    case OP_SUB:
        __asm__ volatile goto(A64_TWO "fsub d0, d0, d1\n\t" A64_DST A64_ORDERED
            : A64_NUM_OUTPUTS : A64_STATE, [len] "i"(OP_LEN_SUB) : A64_NUM_CLOBBERS : miss);
        return (Arm64Step){ ip + OP_LEN_SUB, next, 1 };
    case OP_MUL:
        __asm__ volatile goto(A64_TWO "fmul d0, d0, d1\n\t" A64_DST A64_ORDERED
            : A64_NUM_OUTPUTS : A64_STATE, [len] "i"(OP_LEN_MUL) : A64_NUM_CLOBBERS : miss);
        return (Arm64Step){ ip + OP_LEN_MUL, next, 1 };
    case OP_DIV:
        __asm__ volatile goto(A64_TWO "fdiv d0, d0, d1\n\t" A64_DST A64_ORDERED
            : A64_NUM_OUTPUTS : A64_STATE, [len] "i"(OP_LEN_DIV) : A64_NUM_CLOBBERS : miss);
        return (Arm64Step){ ip + OP_LEN_DIV, next, 1 };
    case OP_ADD_I8_N:
        __asm__ volatile goto(A64_IMM "fadd d0, d0, d1\n\t" A64_DST A64_ORDERED
            : A64_NUM_OUTPUTS : A64_STATE, [len] "i"(OP_LEN_ADD_I8_N) : A64_NUM_CLOBBERS : miss);
        return (Arm64Step){ ip + OP_LEN_ADD_I8_N, next, 1 };
    /* Increment by zero is conversion, preserving -0. */
    case OP_INC_DEC:
        __asm__ volatile goto(A64_IMM "cbz %w[b], %l[miss]\n\t"
            "fadd d0, d0, d1\n\t" A64_DST A64_ORDERED
            : A64_NUM_OUTPUTS : A64_STATE, [len] "i"(OP_LEN_INC_DEC) : A64_NUM_CLOBBERS : miss);
        return (Arm64Step){ ip + OP_LEN_INC_DEC, next, 1 };
    case OP_NEG:
        __asm__ volatile goto("ldrb %w[a], [%x[pc], #2]\n\t" A64_DST
            "ldr d0, [%x[r], %x[a], lsl #3]\n\tfneg d0, d0\n\t" A64_ORDERED
            : A64_NUM_OUTPUTS : A64_STATE, [len] "i"(OP_LEN_NEG) : A64_NUM_CLOBBERS : miss);
        return (Arm64Step){ ip + OP_LEN_NEG, next, 1 };
    case OP_BIT_AND:
        __asm__ volatile goto(A64_INT_A A64_INT_B
            "and %w[a], %w[a], %w[b]\n\tscvtf d0, %w[a]\n\t" A64_NEXT A64_STORE_D
            : A64_NUM_OUTPUTS : A64_STATE, [len] "i"(OP_LEN_BIT_AND) : A64_NUM_CLOBBERS : miss);
        return (Arm64Step){ ip + OP_LEN_BIT_AND, next, 1 };
    case OP_BIT_OR:
        __asm__ volatile goto(A64_INT_A A64_INT_B
            "orr %w[a], %w[a], %w[b]\n\tscvtf d0, %w[a]\n\t" A64_NEXT A64_STORE_D
            : A64_NUM_OUTPUTS : A64_STATE, [len] "i"(OP_LEN_BIT_OR) : A64_NUM_CLOBBERS : miss);
        return (Arm64Step){ ip + OP_LEN_BIT_OR, next, 1 };
    case OP_SHL:
        __asm__ volatile goto(A64_INT_A A64_INT_B
            "lsl %w[a], %w[a], %w[b]\n\tscvtf d0, %w[a]\n\t" A64_NEXT A64_STORE_D
            : A64_NUM_OUTPUTS : A64_STATE, [len] "i"(OP_LEN_SHL) : A64_NUM_CLOBBERS : miss);
        return (Arm64Step){ ip + OP_LEN_SHL, next, 1 };
    case OP_SHR:
        __asm__ volatile goto(A64_INT_A A64_INT_B
            "asr %w[a], %w[a], %w[b]\n\tscvtf d0, %w[a]\n\t" A64_NEXT A64_STORE_D
            : A64_NUM_OUTPUTS : A64_STATE, [len] "i"(OP_LEN_SHR) : A64_NUM_CLOBBERS : miss);
        return (Arm64Step){ ip + OP_LEN_SHR, next, 1 };
    case OP_USHR:
        __asm__ volatile goto(A64_INT_A A64_INT_B
            "lsr %w[a], %w[a], %w[b]\n\tucvtf d0, %w[a]\n\t" A64_NEXT A64_STORE_D
            : A64_NUM_OUTPUTS : A64_STATE, [len] "i"(OP_LEN_USHR) : A64_NUM_CLOBBERS : miss);
        return (Arm64Step){ ip + OP_LEN_USHR, next, 1 };
    case OP_BIT_AND_I8_N:
        __asm__ volatile goto(A64_INT_A A64_INT_I8
            "and %w[a], %w[a], %w[b]\n\tscvtf d0, %w[a]\n\t" A64_NEXT A64_STORE_D
            : A64_NUM_OUTPUTS : A64_STATE, [len] "i"(OP_LEN_BIT_AND_I8_N) : A64_NUM_CLOBBERS : miss);
        return (Arm64Step){ ip + OP_LEN_BIT_AND_I8_N, next, 1 };
    case OP_BIT_AND_U16_N:
        __asm__ volatile goto(A64_INT_A A64_INT_U16
            "and %w[a], %w[a], %w[b]\n\tscvtf d0, %w[a]\n\t" A64_NEXT A64_STORE_D
            : A64_NUM_OUTPUTS : A64_STATE, [len] "i"(OP_LEN_BIT_AND_U16_N) : A64_NUM_CLOBBERS : miss);
        return (Arm64Step){ ip + OP_LEN_BIT_AND_U16_N, next, 1 };
    case OP_SHR_I8:
        __asm__ volatile goto(A64_INT_A A64_INT_I8
            "asr %w[a], %w[a], %w[b]\n\tscvtf d0, %w[a]\n\t" A64_NEXT A64_STORE_D
            : A64_NUM_OUTPUTS : A64_STATE, [len] "i"(OP_LEN_SHR_I8) : A64_NUM_CLOBBERS : miss);
        return (Arm64Step){ ip + OP_LEN_SHR_I8, next, 1 };
    case OP_BIT_NOT:
        __asm__ volatile goto(A64_INT_A
            "mvn %w[a], %w[a]\n\tscvtf d0, %w[a]\n\t" A64_NEXT A64_STORE_D
            : A64_NUM_OUTPUTS : A64_STATE, [len] "i"(OP_LEN_BIT_NOT) : A64_NUM_CLOBBERS : miss);
        return (Arm64Step){ ip + OP_LEN_BIT_NOT, next, 1 };
    default: break;
    }
miss:
    return (Arm64Step){0};
}

/* Infallible loads advance the PC before dispatch.
 * There are no C fallback edges from the asm that updates the PC. */
#define A64_LOAD_TARGET A64_ROUTE( \
    "add %x[pc], %x[pc], #%c[len]\n\t" \
    "ldr %x[next], [%x[table], %x[pc], lsl #3]\n\t", \
    "ldrb %w[op], [%x[pc], #%c[len]]!\n\t" A64_TARGET)
#define A64_LOAD_OUTPUTS A64_TMP(next), [pc] "+&r"(ip), A64_TMP(a), A64_TMP(dst), A64_TMP(op)
#define A64_LOAD_INPUTS [r] "r"(regs), A64_TABLE

IBEX_ALWAYS_INLINE Arm64Step arm64_load(
    uint8_t operation, const VmState *vm, const CallFrame *fp,
    const uint8_t *ip, uint64_t *regs, Arm64Table jt
) {
    void *next;
    uint64_t a, b, dst, op;
    switch (operation) {
    case OP_LOAD_THIS:
        __asm__ volatile(A64_DST "ldr %x[a], [%x[frame], #%c[off]]\n\t"
            A64_LOAD_TARGET A64_STORE_X
            : A64_LOAD_OUTPUTS : A64_LOAD_INPUTS, [len] "i"(OP_LEN_LOAD_THIS),
              [frame] "r"(fp), [off] "i"(offsetof(CallFrame, this_val))
            : A64_NUM_CLOBBERS);
        return (Arm64Step){ ip, next, 1 };
    case OP_LOAD_GLOBAL:
        __asm__ volatile(A64_DST "ldr %w[a], [%x[vm], #%c[off]]\n\t"
            "orr %x[a], %x[a], #0xfffe000000000000\n\t"
            A64_LOAD_TARGET A64_STORE_X
            : A64_LOAD_OUTPUTS : A64_LOAD_INPUTS, [len] "i"(OP_LEN_LOAD_GLOBAL),
              [vm] "r"(vm), [off] "i"(offsetof(VmState, global_obj))
            : A64_NUM_CLOBBERS);
        return (Arm64Step){ ip, next, 1 };
    case OP_LOAD_ZERO:
        __asm__ volatile(A64_DST
            A64_LOAD_TARGET "str xzr, [%x[r], %x[dst], lsl #3]\n\t"
            : A64_LOAD_OUTPUTS : A64_LOAD_INPUTS, [len] "i"(OP_LEN_LOAD_ZERO)
            : A64_NUM_CLOBBERS);
        return (Arm64Step){ ip, next, 1 };
    case OP_LOAD_UNDEF:
        __asm__ volatile(A64_DST "mov %x[a], #0x800000000000\n\tmovk %x[a], #0xfff9, lsl #48\n\t"
            A64_LOAD_TARGET A64_STORE_X
            : A64_LOAD_OUTPUTS : A64_LOAD_INPUTS, [len] "i"(OP_LEN_LOAD_UNDEF)
            : A64_NUM_CLOBBERS);
        return (Arm64Step){ ip, next, 1 };
    case OP_LOAD_NULL:
        __asm__ volatile(A64_DST "mov %x[a], #0xfffa000000000000\n\t"
            A64_LOAD_TARGET A64_STORE_X
            : A64_LOAD_OUTPUTS : A64_LOAD_INPUTS, [len] "i"(OP_LEN_LOAD_NULL)
            : A64_NUM_CLOBBERS);
        return (Arm64Step){ ip, next, 1 };
    case OP_LOAD_FALSE:
        __asm__ volatile(A64_DST A64_FALSE
            A64_LOAD_TARGET A64_STORE_X
            : A64_LOAD_OUTPUTS : A64_LOAD_INPUTS, [len] "i"(OP_LEN_LOAD_FALSE)
            : A64_NUM_CLOBBERS);
        return (Arm64Step){ ip, next, 1 };
    case OP_LOAD_I16:
        __asm__ volatile(A64_DST "ldrsh %w[a], [%x[pc], #2]\n\tscvtf d0, %w[a]\n\t"
            A64_LOAD_TARGET A64_STORE_D
            : A64_LOAD_OUTPUTS : A64_LOAD_INPUTS, [len] "i"(OP_LEN_LOAD_I16)
            : A64_NUM_CLOBBERS);
        return (Arm64Step){ ip, next, 1 };
    case OP_LOAD_CONST_F64:
        __asm__ volatile goto(
            "ldr %x[a], [%x[vm], #%c[off]]\n\t"
            "ldrh %w[b], [%x[pc], #2]\n\t" A64_DST
            "ldr d0, [%x[a], %x[b], lsl #3]\n\t" A64_ORDERED
            : A64_NUM_OUTPUTS : A64_STATE, [len] "i"(OP_LEN_LOAD_CONST_F64), [vm] "r"(vm),
              [off] "i"(offsetof(VmState, consts)) : A64_NUM_CLOBBERS : miss);
        return (Arm64Step){ ip + OP_LEN_LOAD_CONST_F64, next, 1 };
    default: break;
    }
miss:
    return (Arm64Step){0};
}
#endif

/* @ref LLP 0030.002#4 — own data reads and prototype reads are distinct
 * proofs. Keep the cached slot and its guard in the same PIC way.
 * The four-way C lookup handles every unrecognized receiver and value. */
#ifdef IBEX_ARM64_DISPATCH
_Static_assert(sizeof(Pic4) == 64 && PIC_OWN_INLINE == 1u && PIC_OWN_OVERFLOW == 2u &&
               PIC_PROTO_INLINE == 3u && PIC_PROTO_OVERFLOW == 6u &&
               CELL_OBJECT == 2u && SYNTH_SHAPE_STRING == 0xffffff01u, "ARM64 property tags");
_Static_assert(OFF_OBJ_OVERFLOW == 8u && OFF_OBJ_SLOTS == 16u &&
               OFF_SVA_LEN == 8u && OFF_SVA_SLOTS == 16u, "ARM64 slot layout");
_Static_assert(STAG_OBJECT == 0u && STAG_STRING == 1u && STAG_BIGINT == 2u &&
               STAG_BOXED_DOUBLE == 3u && STAG_SMI == 4u && STAG_CELL == 5u &&
               STAG_SYM_OR_CAP == 6u && STAG_IMMEDIATE == 7u &&
               SV_EMPTY == 7u && SV_UNDEFINED == 15u && SV_NULL == 23u &&
               SV_FALSE == 31u && SV_TRUE == 39u && ETAG_EMPTY == UINT64_C(0xfff9000000000000) &&
               CANONICAL_NAN_BITS == UINT64_C(0x7ff8000000000000), "ARM64 compact values");

/* Force the field/call width into the actual decoding instruction.
 * Otherwise Clang can keep unrelated immediates live across the whole
 * computed-goto table, including cases that never read these operands. */
#define FIELD_HEADER(width_) do { \
    __asm__ volatile("ldrb %w[slot], [%x[pc], #%c[idx]]\n\t" \
                     "add %x[next], %x[pc], #%c[len]" \
        : [slot] "=&r"(sh_u8), [next] "=&r"(sh_next) \
        : [pc] "r"(ip), [idx] "i"((width_) - 1u), [len] "i"(width_) \
        : "memory"); \
} while (0)
#define CALL_HEADER(width_) do { \
    __asm__ volatile("ldrb %w[slot], [%x[pc], #%c[idx]]" \
        : [slot] "=&r"(sh_u8) \
        : [pc] "r"(ip), [idx] "i"((width_) - 1u) \
        : "memory"); \
} while (0)

_Static_assert(sizeof(PicEntry) == 16 && offsetof(PicEntry, shape_id) == 0 &&
               offsetof(PicEntry, aux_u32) == 4 && offsetof(PicEntry, slot) == 8 &&
               offsetof(PicEntry, kind_epoch) == 12, "ARM64 property entry");

/* Compact immediate indexes 1..3 give consecutive tags at bit 47. Index
 * 4 uses the false tag plus a one-bit payload. Empty must miss. */
#define A64_IMMEDIATE \
    "sub %w[key], %w[a], #15\n\t" \
    "cmp %w[key], #24\n\t" \
    "b.hi %l[miss]\n\t" \
    "lsr %w[key], %w[a], #3\n\t" \
    "cset %w[kind], eq\n\t" \
    "sub %w[key], %w[key], %w[kind]\n\t" \
    "mov %x[a], #0xfff9000000000000\n\t" \
    "add %x[a], %x[a], %x[key], lsl #47\n\t" \
    "orr %x[a], %x[a], %x[kind]\n\t"
#define A64_BOXED \
    "add %x[key], %x[cage], %x[a]\n\t" \
    "ldur %x[a], [%x[key], #5]\n\t" /* payload at +8, compact tag 3 */ \
    "fmov d0, %x[a]\n\t" \
    "mov %x[kind], #0x7ff8000000000000\n\t" \
    "fcmp d0, d0\n\t" \
    "csel %x[a], %x[a], %x[kind], vc\n\t"
#define A64_FIELD_VALUE \
    "1: add %x[a], %x[a], %w[slot], uxtw #2\n\t" \
    "ldr %w[a], [%x[a], #16]\n\t" \
    A64_DECODE_FIELD(A64_NEXT)
#define A64_DECODE_FIELD(next_) \
    "and %w[kind], %w[a], #7\n\t" \
    "cbnz %w[kind], 2f\n\t" \
    "orr %x[a], %x[a], #0xfffe000000000000\n\t" \
    next_ A64_STORE_X "b 9f\n\t" \
    "2: cmp %w[kind], #4\n\t" \
    "b.ne 3f\n\t" \
    "asr %w[a], %w[a], #3\n\t" \
    "scvtf d0, %w[a]\n\t" \
    next_ A64_STORE_D "b 9f\n\t" \
    "3: cmp %w[kind], #1\n\t" \
    "b.ne 4f\n\t" \
    "sub %w[a], %w[a], #1\n\t" \
    "orr %x[a], %x[a], #0xfffc000000000000\n\t" \
    next_ A64_STORE_X "b 9f\n\t" \
    "4: cmp %w[kind], #3\n\t" \
    "b.eq 5f\n\t" \
    "cmp %w[kind], #7\n\t" \
    "b.ne %l[miss]\n\t" A64_IMMEDIATE "b 6f\n\t" \
    "5: " A64_BOXED "6: " next_ A64_STORE_X "b 9f\n\t"

/* @ref LLP 0030.002#4 — a prototype read uses the selected way's
 * holder as well as its epoch and slot. Advance the whole entry. */
#define A64_NEXT_FIELD_WAY \
    "add %x[key], %x[key], #16\n\t" \
    "ldr %w[actual], [%x[key]]\n\t" \
    "cmp %x[actual], %x[header], lsr #32\n\t"

IBEX_ALWAYS_INLINE Arm64Step arm64_get_field(
    const VmState *vm, const uint8_t *cage, const uint8_t *ip,
    const Pic4 *ics, uint64_t *regs, Arm64Table jt
) {
    void *next;
    uint64_t a, slot, header, key, expected, actual, kind, test, op, dst, receiver;
    __asm__ volatile goto(
        "ldrb %w[a], [%x[pc], #2]\n\t"
        "ldrb %w[key], [%x[pc], #4]\n\t"
        "ldr %x[receiver], [%x[r], %x[a], lsl #3]\n\t"
        "add %x[key], %x[caches], %x[key], lsl #6\n\t" A64_DST
        "ldr %w[actual], [%x[key]]\n\t"
        "ldp %w[slot], %w[expected], [%x[key], #8]\n\t"
        "asr %x[a], %x[receiver], #48\n\t"
        "cmn %x[a], #2\n\t"
        "b.ne Lfield_string_%=\n\t"
        "add %x[a], %x[cage], %w[receiver], uxtw\n\t"
        "ldr %x[header], [%x[a]]\n\t"
        "and %w[kind], %w[header], #255\n\t"
        "cmp %x[actual], %x[header], lsr #32\n\t"
        "ccmp %w[kind], #2, #0, eq\n\t"
        "b.ne Lfield_other_%=\n\t"
        "and %w[kind], %w[expected], #255\n\t"
        "cmp %w[kind], #1\n\t"
        "b.ne Lfield_shape_%=\n\t"
        "cmp %w[slot], %w[header], lsr #16\n\t"
        "b.hs %l[miss]\n\t"
        A64_FIELD_VALUE
        "Lfield_other_%=:\n\t"
        "cmp %w[kind], #2\n\t"
        "b.ne %l[miss]\n\t"
#ifdef IBEX_DIRECT_DISPATCH
        A64_NEXT_FIELD_WAY
        "b.eq Lfield_found_%=\n\t"
        A64_NEXT_FIELD_WAY
        "b.eq Lfield_found_%=\n\t"
        A64_NEXT_FIELD_WAY
        "b.ne %l[miss]\n\t"
        "Lfield_found_%=:\n\t"
        "ldp %w[slot], %w[expected], [%x[key], #8]\n\t"
        "and %w[kind], %w[expected], #255\n\t"
        "cmp %w[kind], #1\n\t"
        "b.ne Lfield_shape_%=\n\t"
        "cmp %w[slot], %w[header], lsr #16\n\t"
        "b.lo 1b\n\t"
        "b %l[miss]\n\t"
#else
        "ldr %w[actual], [%x[key], #16]\n\t"
        "ldp %w[slot], %w[expected], [%x[key], #24]\n\t"
        "cmp %x[actual], %x[header], lsr #32\n\t"
        "b.ne %l[miss]\n\t"
        "and %w[kind], %w[expected], #255\n\t"
        "cmp %w[kind], #%c[absent_kind]\n\t"
        "b.eq Lfield_absent_%=\n\t"
        "cmp %w[kind], #1\n\t"
        "b.ne %l[miss]\n\t"
        "cmp %w[slot], %w[header], lsr #16\n\t"
        "b.lo 1b\n\t"
        "b %l[miss]\n\t"
#endif
        "Lfield_shape_%=:\n\t"
        "cmp %w[kind], #2\n\t"
        "b.eq Lfield_own_overflow_%=\n\t"
        "cmp %w[kind], #%c[absent_kind]\n\t"
        "b.ne Lfield_proto_%=\n\t"
        "Lfield_absent_%=:\n\t"
        "ldr %w[test], [%x[vm], #%c[epoch]]\n\t"
        "and %w[test], %w[test], #0xffffff\n\t"
        "cmp %w[test], %w[expected], lsr #8\n\t"
        "b.eq %l[absent]\n\t"
        "b %l[miss]\n\t"
        "Lfield_string_%=:\n\t"
        "cmn %x[a], #4\n\t"
        "b.ne %l[miss]\n\t"
        "cmn %w[actual], #255\n\t"
        "b.ne %l[miss]\n\t"
        "and %w[kind], %w[expected], #255\n\t"
        "Lfield_proto_%=:\n\t"
        "cmp %w[kind], #3\n\t"
        "ccmp %w[kind], #6, #4, ne\n\t"
        "b.ne %l[miss]\n\t"
        "ldr %w[test], [%x[vm], #%c[epoch]]\n\t"
        "ldr %w[actual], [%x[key], #4]\n\t"
        "and %w[test], %w[test], #0xffffff\n\t"
        "cmp %w[test], %w[expected], lsr #8\n\t"
        "b.ne %l[miss]\n\t"
        "add %x[a], %x[cage], %x[actual]\n\t"
        "cmp %w[kind], #3\n\t"
        "b.eq 1b\n\t"
        "b Lfield_overflow_%=\n\t"
        "Lfield_own_overflow_%=:\n\t"
        "ldr %w[test], [%x[key], #4]\n\t"
        "add %w[slot], %w[slot], %w[test]\n\t"
        "cmp %w[slot], %w[header], lsr #16\n\t"
        "b.lo 1b\n\t"
        "sub %w[slot], %w[slot], %w[header], lsr #16\n\t"
        "Lfield_overflow_%=:\n\t"
        "ldr %w[a], [%x[a], #8]\n\t"
        "cbz %w[a], %l[miss]\n\t"
        "add %x[a], %x[cage], %x[a]\n\t"
        "ldr %w[test], [%x[a], #8]\n\t"
        "cmp %w[slot], %w[test]\n\t"
        "b.hs %l[miss]\n\t"
        "b 1b\n\t"
        "9:\n\t"
        : A64_TMP(next), A64_TMP(a), A64_TMP(slot), A64_TMP(header), A64_TMP(key),
          A64_TMP(expected), A64_TMP(actual), A64_TMP(kind), A64_TMP(test),
          A64_TMP(op), A64_TMP(dst), A64_TMP(receiver)
        : A64_STATE, [cage] "r"(cage), [caches] "r"(ics), [vm] "r"(vm),
          [absent_kind] "i"(PIC_ABSENT), [len] "i"(OP_LEN_GET_BY_ID8), [epoch] "i"(offsetof(VmState, proto_epoch))
        : "v0", "cc", "memory" : miss, absent);
    return (Arm64Step){ ip + OP_LEN_GET_BY_ID8, next, 1 };
absent: {
    const uint8_t *resume = finish_missing_field(ip, regs);
#ifdef IBEX_DIRECT_DISPATCH
    void *target = jt.direct ? (void *)*dispatch_words(jt, resume)
                             : ((void *const *)jt.base)[*resume];
    return (Arm64Step){ resume, target, 1 };
#else
    return (Arm64Step){ resume, jt[*resume], 1 };
#endif
}
miss:
    return (Arm64Step){0};
}
#undef A64_NEXT_FIELD_WAY
#else
#define FIELD_HEADER(width_) do { sh_u8 = ip[(width_) - 1u]; sh_next = ip + (width_); } while (0)
#define CALL_HEADER(width_) do { sh_u8 = ip[(width_) - 1u]; } while (0)
#endif

/* @ref LLP 0001#3.1 — a capture is a SmallValue. Its low bits distinguish
 * immutable pointers, shared cell references, numbers, symbols and host
 * capabilities. A cell's contents follow the same encoding. */
#ifdef IBEX_ARM64_DISPATCH
_Static_assert(OFF_CL_UPVALS == 24u && OFF_UPVAL_VALUE == 8u && OFF_BD_VALUE == 8u &&
               PTAG_BIGINT == UINT64_C(0xfffd000000000000) &&
               PTAG_CELL == UINT64_C(0xffff000000000000) &&
               ETAG_SYMBOL == UINT64_C(0xfffb000000000000) &&
               ETAG_HOST_CAP == UINT64_C(0xfffb800000000000), "ARM64 capture encoding");


#define A64_CAPTURE_RESULTS A64_TMP(next), A64_TMP(a), A64_TMP(key), A64_TMP(kind), A64_TMP(op), A64_TMP(dst)

IBEX_ALWAYS_INLINE Arm64Step arm64_capture(
    uint8_t operation, const uint8_t *ip, const CallFrame *fp,
    const uint8_t *cage, uint64_t *regs, Arm64Table jt
) {
    uint64_t a, key, kind, op, dst;
    void *next;
    switch (operation) {
    case OP_GET_UPVAL:
        __asm__ volatile goto(
            "ldr %w[a], [%x[frame], #32]\n\t"
            "ldrb %w[key], [%x[pc], #2]\n\t" A64_DST
            "add %x[a], %x[cage], %x[a]\n\t"
            "add %x[a], %x[a], %x[key], lsl #2\n\t"
            "ldr %w[a], [%x[a], #24]\n\t"
            "and %w[kind], %w[a], #7\n\t"
            "cbz %w[kind], 1f\n\t"
            "cmp %w[kind], #5\n\t"
            "b.ne %l[miss]\n\t"
            "sub %w[a], %w[a], #5\n\t"
            "orr %x[a], %x[a], #0xffff000000000000\n\t"
            A64_NEXT A64_STORE_X "b 2f\n\t"
            "1: orr %x[a], %x[a], #0xfffe000000000000\n\t"
            A64_NEXT A64_STORE_X "2:\n\t"
            : A64_CAPTURE_RESULTS
            : A64_STATE, [cage] "r"(cage), [len] "i"(OP_LEN_GET_UPVAL), [frame] "r"(fp)
            : A64_NUM_CLOBBERS : miss);
        return (Arm64Step){ ip + OP_LEN_GET_UPVAL, next, 1 };
    /* Keep the small-integer branch continuation in C. */
    case OP_LOAD_CELL:
        __asm__ volatile goto(
            "ldrb %w[a], [%x[pc], #2]\n\t" A64_DST
            "ldr %x[a], [%x[r], %x[a], lsl #3]\n\t"
            "add %x[a], %x[cage], %w[a], uxtw\n\t"
            "ldr %w[a], [%x[a], #8]\n\t"
            "and %w[kind], %w[a], #7\n\t"
            "cbnz %w[kind], 1f\n\t"
            "orr %x[a], %x[a], #0xfffe000000000000\n\t"
            A64_NEXT A64_STORE_X "b 4f\n\t"
            "1: cmp %w[kind], #1\n\t"
            "b.ne 2f\n\t"
            "sub %w[a], %w[a], #1\n\t"
            "orr %x[a], %x[a], #0xfffc000000000000\n\t"
            A64_NEXT A64_STORE_X "b 4f\n\t"
            "2: cmp %w[kind], #3\n\t"
            "b.eq 3f\n\t"
            "cmp %w[kind], #7\n\t"
            "b.ne %l[miss]\n\t" A64_IMMEDIATE "b 5f\n\t"
            "3: " A64_BOXED "5: " A64_NEXT A64_STORE_X "4:\n\t"
            : A64_CAPTURE_RESULTS
            : A64_STATE, [cage] "r"(cage), [len] "i"(OP_LEN_LOAD_CELL)
            : A64_NUM_CLOBBERS : miss);
        return (Arm64Step){ ip + OP_LEN_LOAD_CELL, next, 1 };
    /* A signed 29-bit exact bitwise round trip rules out -0 and heap pointers. */
    case OP_STORE_CELL:
        __asm__ volatile goto(
            "ldrb %w[a], [%x[pc], #2]\n\t" A64_DST
            "ldr %x[a], [%x[r], %x[a], lsl #3]\n\t"
            "ldr %x[dst], [%x[r], %x[dst], lsl #3]\n\t"
            "add %x[dst], %x[cage], %w[dst], uxtw\n\t"
            "fmov d0, %x[a]\n\t"
            "fcvtzs %w[key], d0\n\t"
            "sbfx %w[key], %w[key], #0, #29\n\t"
            "scvtf d1, %w[key]\n\t"
            "fmov %x[kind], d1\n\t"
            "cmp %x[kind], %x[a]\n\t"
            "b.ne %l[miss]\n\t"
            "mov %w[a], #4\n\t"
            "orr %w[a], %w[a], %w[key], lsl #3\n\t" A64_NEXT
            "str %w[a], [%x[dst], #8]\n\t"
            : A64_CAPTURE_RESULTS
            : A64_STATE, [cage] "r"(cage), [len] "i"(OP_LEN_STORE_CELL)
            : A64_NUM_CLOBBERS : miss);
        return (Arm64Step){ ip + OP_LEN_STORE_CELL, next, 1 };
    default: break;
    }
miss:
    return (Arm64Step){0};
}

/* TBL selects the second-highest tag byte from the compact tag. Zero
 * signals a nonpointer lane. Scalar pointer biases both remove STAG and
 * insert PTAG in one addition, including for an interior cell reference.
 * Keep this constant in read-only data, separate from the instruction page. */
typedef struct {
    uint8_t tags[16];
    uint64_t biases[8];
    uint64_t immediates[5];
} Arm64CaptureData;
_Static_assert(offsetof(Arm64CaptureData, biases) == 16 && offsetof(Arm64CaptureData, immediates) == 80,
               "ARM64 capture metadata");
static const Arm64CaptureData arm_capture_data = {
    { 254, 252, 253, 0, 0, 255, 0, 0 },
    { PTAG_OBJECT, PTAG_STRING - 1, PTAG_BIGINT - 2, 0, 0, PTAG_CELL - 5, 0, 0 },
    { ETAG_EMPTY, ETAG_UNDEFINED, ETAG_NULL, ETAG_FALSE, ETAG_TRUE },
};

#define A64_CAPTURE_GROUP \
    "cmp %w[count], #4\n\t" \
    "b.lo 2f\n\t" \
    "movi v2.4s, #7\n\t" \
    "ldr q3, [%x[data]]\n\t" \
    "1: ldr q0, [%x[src]]\n\t" \
    "and v1.16b, v0.16b, v2.16b\n\t" \
    "tbl v1.16b, {v3.16b}, v1.16b\n\t" \
    "uminv b4, v1.16b\n\t" \
    "umov %w[a], v4.b[0]\n\t" \
    "cbz %w[a], 3f\n\t" \
    "bic v0.16b, v0.16b, v2.16b\n\t" \
    "shl v1.4s, v1.4s, #16\n\t" \
    "orr v1.4s, #255, lsl #24\n\t" \
    "zip1 v4.4s, v0.4s, v1.4s\n\t" \
    "zip2 v5.4s, v0.4s, v1.4s\n\t" \
    "stp q4, q5, [%x[dst]], #32\n\t" \
    "add %x[src], %x[src], #16\n\t" \
    "sub %w[count], %w[count], #4\n\t" \
    "cmp %w[count], #4\n\t" \
    "b.hs 1b\n\t" \
    "2: cbz %w[count], 9f\n\t"

/* Once any output has been written the entire range must finish here.
 * The scalar tail implements every unpack_sv case without allocation. */
IBEX_ALWAYS_INLINE Arm64Step arm64_capture_range(
    const uint8_t *ip, const CallFrame *fp, const uint8_t *cage,
    uint64_t *regs, Arm64Table jt
) {
    void *next;
    uint64_t a, key, kind, dst, src, count, op, bias;
    __asm__ volatile(
        "ldr %w[src], [%x[frame], #32]\n\t"
        "ldrb %w[count], [%x[pc], #3]\n\t"
        "ldrb %w[a], [%x[pc], #2]\n\t" A64_DST
        "add %x[src], %x[cage], %x[src]\n\t"
        "add %x[src], %x[src], %x[a], lsl #2\n\t"
        "add %x[src], %x[src], #24\n\t"
        "add %x[dst], %x[r], %x[dst], lsl #3\n\t"
        "add %x[bias], %x[data], #16\n\t"
        A64_CAPTURE_GROUP
        "3: ldr %w[a], [%x[src]], #4\n\t"
        "and %w[kind], %w[a], #7\n\t"
        "ldr %x[key], [%x[bias], %x[kind], lsl #3]\n\t"
        "cbz %x[key], 5f\n\t"
        "add %x[a], %x[a], %x[key]\n\t"
        "4: str %x[a], [%x[dst]], #8\n\t"
        "subs %w[count], %w[count], #1\n\t"
        "b.ne 3b\n\t"
        "b 9f\n\t"
        "5: cmp %w[kind], #4\n\t"
        "b.ne 6f\n\t"
        "asr %w[a], %w[a], #3\n\t"
        "scvtf d0, %w[a]\n\t"
        "fmov %x[a], d0\n\t"
        "b 4b\n\t"
        "6: cmp %w[kind], #6\n\t"
        "b.ne 7f\n\t"
        "ubfx %x[key], %x[a], #3, #1\n\t"
        "lsr %w[a], %w[a], #4\n\t"
        "movk %x[a], #0xfffb, lsl #48\n\t"
        "orr %x[a], %x[a], %x[key], lsl #47\n\t"
        "b 4b\n\t"
        "7: cmp %w[kind], #3\n\t"
        "b.ne 8f\n\t" A64_BOXED "b 4b\n\t"
        "8: lsr %w[a], %w[a], #3\n\t"
        "cmp %w[a], #4\n\t"
        "csel %w[a], %w[a], wzr, ls\n\t"
        "add %x[key], %x[bias], #64\n\t"
        "ldr %x[a], [%x[key], %x[a], lsl #3]\n\t"
        "b 4b\n\t"
        "9: " A64_LOAD_TARGET
        : A64_TMP(next), [pc] "+&r"(ip), A64_TMP(a), A64_TMP(key), A64_TMP(kind),
          A64_TMP(dst), A64_TMP(src), A64_TMP(count), A64_TMP(op), A64_TMP(bias)
        : [r] "r"(regs), A64_TABLE, [frame] "r"(fp), [cage] "r"(cage),
          [data] "r"(&arm_capture_data), [len] "i"(OP_LEN_GET_UPVALS)
        : "v0", "v1", "v2", "v3", "v4", "v5", "cc", "memory");
    return (Arm64Step){ ip, next, 1 };
}
#endif
