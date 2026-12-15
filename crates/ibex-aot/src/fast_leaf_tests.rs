//! Unit tests for rollback-safe nursery allocations and entry-block filters in `fast_leaf`.

use crate::analyze::analyze_function;
use crate::fast_leaf::{is_fast_ctor_candidate_in, is_fast_leaf_candidate};
use ibex_bc::verify_module_header;
use ibex_compile::{CompileOptions, compile_source};

fn check_named(src: &str, name: &str, ctor: bool) -> bool {
    let ibc = compile_source(src, &CompileOptions::default()).expect("compile");
    let view = verify_module_header(&ibc).expect("verify");
    for id in 0..view.header.num_functions {
        let meta = view.function_meta(id).unwrap();
        if view
            .string_entry(meta.name_str)
            .is_some_and(|se| !se.is_two_byte && se.raw == name.as_bytes())
        {
            let fa = analyze_function(&view, id).expect("analyze");
            return if ctor {
                is_fast_ctor_candidate_in(&view, &fa)
            } else {
                is_fast_leaf_candidate(&view, &fa)
            };
        }
    }
    panic!("function {name} not found");
}

#[test]
fn fast_leaf_and_ctor_rollback_safe_alloc_eligibility() {
    // Zero-arg global Array(), literal arrays/objects, and numeric array templates qualify.
    assert!(check_named("function WithNewArray() { this.elms = new Array(); }", "WithNewArray", true));
    assert!(check_named("function WithCallArray() { this.elms = Array(); }", "WithCallArray", true));
    assert!(check_named("function WithEmptyLit() { this.elms = []; this.meta = {}; }", "WithEmptyLit", true));
    assert!(check_named("function WithNumBuf() { this.coords = [0, 1.5]; }", "WithNumBuf", true));
    assert!(check_named("function MakeEmpty() { return []; }", "MakeEmpty", false));
    assert!(check_named("function MakeArrayCtor() { return new Array(); }", "MakeArrayCtor", false));

    // Conditional cold string-concat branches must NOT disqualify viable numeric paths.
    assert!(check_named(
        "function CondStrLeaf(x, flag) { if (flag) return 'k' + x; return x + 1; }",
        "CondStrLeaf",
        false
    ));
    assert!(check_named(
        "function CondStrCtor(x, flag) { this.elms = []; if (flag) this.k = 'k' + x; else this.k = x + 1; }",
        "CondStrCtor",
        true
    ));

    // Non-Array constructors/calls, 1-arg Array(n), lexically shadowed Array, non-numeric or
    // oversized (>16) array buffers, hole literals, unavoidable entry-block string-Add bails,
    // and post-mutation allocations are rejected to avoid bailout waste or UB.
    assert!(!check_named("function Child() { this.x = 1; } function Wrap() { this.c = new Child(); }", "Wrap", true));
    assert!(!check_named("function helper() { return 1; } function WrapCall() { this.v = helper(); }", "WrapCall", true));
    assert!(!check_named("function ParamFactory(F) { this.v = new F(); }", "ParamFactory", true));
    assert!(!check_named("function SizedArr(n) { this.a = new Array(n); }", "SizedArr", true));
    assert!(!check_named("function outer() { function Array() {} return function Shadowed() { this.a = new Array(); }; }", "Shadowed", true));
    assert!(!check_named("function StrBuf() { this.tags = ['a', 'b']; }", "StrBuf", true));
    assert!(!check_named("function BigBuf() { this.n = [0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16]; }", "BigBuf", true));
    assert!(!check_named("function Hole() { return [,,,,,]; }", "Hole", false));
    assert!(!check_named("function StrConcat(k) { this.tags = []; this.key = 'k' + k; }", "StrConcat", true));
    assert!(!check_named("function PostMutAlloc(other) { other.x = 1; this.a = new Array(); }", "PostMutAlloc", true));
}
