use super::*;

#[test]
fn fast_leaf_first_field_use_codegen_specializes_straight_line_only() {
    let emit_named = |src: &str, name: &str| -> String {
        let ibc = compile_js(src);
        let view = ibex_bc::verify_module_header(&ibc).expect("verify");
        for id in 0..view.header.num_functions {
            let meta = view.function_meta(id).unwrap();
            if view
                .string_entry(meta.name_str)
                .is_some_and(|se| !se.is_two_byte && se.raw == name.as_bytes())
            {
                let fa = ibex_aot::analyze::analyze_function(&view, id).expect("analyze");
                assert!(fa.is_fast_leaf, "{name} should be a fast_leaf candidate");
                let mut out = String::new();
                ibex_aot::fast_leaf::emit_fast_leaf_helper(&mut out, &view, &fa, "t");
                return out;
            }
        }
        panic!("function {name} not found");
    };

    let num_c = emit_named("function numLeaf(o) { return o.x + o.y; }", "numLeaf");
    assert!(num_c.contains("OFF_BD_VALUE"), "expected numeric unpack: {num_c}");
    assert!(num_c.contains("aot_fl_pic_probe_sv("), "numeric leaf should use shared probe: {num_c}");
    assert!(!num_c.contains("unpack_sv("), "numeric leaf should skip generic unpack: {num_c}");

    let obj_c = emit_named("function nestedLeaf(o) { return o.inner.x + 1; }", "nestedLeaf");
    assert!(obj_c.contains("STAG_OBJECT"), "expected object unpack for o.inner: {obj_c}");
    assert!(obj_c.contains("OFF_BD_VALUE"), "expected numeric unpack for .x: {obj_c}");

    let cmp_c = emit_named("function cmpLeaf(a, b) { if (a.x < b.x) return -1; return 1; }", "cmpLeaf");
    assert!(cmp_c.contains("OFF_BD_VALUE"), "expected numeric unpack for JLess: {cmp_c}");

    let br_c = emit_named(
        "function branchLeaf(o, flag) { const v = o.x; if (flag) return v + 1; return v; }",
        "branchLeaf",
    );
    assert!(br_c.contains("unpack_sv("), "branch before use must keep generic unpack: {br_c}");
    assert!(!br_c.contains("OFF_BD_VALUE"), "must not specialize across branch: {br_c}");

    let ov_c = emit_named(
        "function overwriteLeaf(o) { let v = o.x; v = 5; return v + 1; }",
        "overwriteLeaf",
    );
    assert!(ov_c.contains("unpack_sv("), "overwrite before use must keep generic unpack: {ov_c}");
    assert!(!ov_c.contains("OFF_BD_VALUE"), "must not specialize across overwrite: {ov_c}");

    let put_val_c = emit_named("function copyField(dst, src) { dst.x = src.v; }", "copyField");
    assert!(put_val_c.contains("unpack_sv("), "PutById value must keep generic unpack: {put_val_c}");
    assert!(
        put_val_c.contains("_pic->entries[1].shape_id")
            && put_val_c.contains("_pic->entries[2].shape_id")
            && put_val_c.contains("_pic->entries[3].shape_id"),
        "generic load must keep entries[1..3] own-inline probes on the hot path: {put_val_c}"
    );
    assert!(
        !put_val_c.contains("aot_fl_pic_probe_sv(") && !put_val_c.contains("aot_fl_pic_slow_sv("),
        "generic load must not route through specialized or outlined helpers: {put_val_c}"
    );
    assert!(!put_val_c.contains("STAG_OBJECT"), "PutById value must not assume object: {put_val_c}");

    let by_val_c = emit_named("function idxField(o) { return o.arr[o.i]; }", "idxField");
    assert!(by_val_c.contains("STAG_OBJECT"), "GetByVal receiver must specialize object: {by_val_c}");
    assert!(by_val_c.contains("OFF_BD_VALUE"), "GetByVal key must specialize numeric: {by_val_c}");

    // Verify fast_ctor codegen via emit_c_module (avoids coupling to internal ctor-candidate signatures).
    let ctor_ibc = compile_js("class Shift { constructor(p) { this.x = p.x + 1; } } new Shift({ x: 1 });");
    let ctor_c = ibex_aot::emit_c_module(&ctor_ibc).expect("emit");
    let ctor_body: String = ctor_c
        .match_indices("_fast_ctor_")
        .map(|(i, _)| &ctor_c[i..(i + 2000).min(ctor_c.len())])
        .collect();
    assert!(ctor_body.contains("OFF_BD_VALUE"), "fast_ctor should specialize numeric load: {ctor_body}");
}

#[test]
fn aot_fast_leaf_first_field_use_parity_fallbacks_and_ubsan() {
    // Exercises first-use specialized field unpack in fast_leaf: SMI + BoxedDouble (-0.0, NaN,
    // fractions), nested object chains, true overflow slots (`PIC_OWN_OVERFLOW`) and differing
    // inline capacities, prototype slots + `proto_epoch` invalidation via intermediate shadowing,
    // dedicated warmed getter & absent PICs, >4-shape megamorphic fallback, non-numeric values,
    // branches, and register overwrites.
    let src = r#"
        "use strict";
        const _hold = [];
        function opaque(x) { _hold.push(x); return _hold[_hold.length - 1]; }
        const sumNum = opaque(function (o) { return o.x + o.y; });
        const sumOverflow = opaque(function (o) { return o.x + o.y; });
        const readProto = opaque(function (o) { return o.x + o.y; });
        const readGetterOwn = opaque(function (o) { return o.x + o.y; });
        const readGetterProto = opaque(function (o) { return o.x + o.y; });
        const readAbsent = opaque(function (o) { return o.missing + 1; });
        const nestedVal = opaque(function (o) { return o.inner.val * 2.5 + o.arr[o.idx]; });
        const branchVal = opaque(function (o, useNum) { const v = o.x; if (useNum) return v + 1; return v; });
        const overwriteVal = opaque(function (o) { let v = o.x; v = 4; return v * 3; });
        const cmpVal = opaque(function (a, b) { if (a.x < b.x) return -1; return 1; });
        const writeChild = opaque(function (o, v) { o.inner.val = v; return 1; });
        const readGen = opaque(function (o) { return o.x; });
        const readGenOvf = opaque(function (o) { return o.x; });
        const readGenGetter = opaque(function (o) { return o.x; });
        const readGenProto = opaque(function (o) { return o.y; });
        const readGenAbsent = opaque(function (o) { return o.missing; });
        class Shift {
            constructor(p) {
                this.tag = 1;
                this.x = p.x + 1;
            }
        }

        // 2-level prototype chain so shadowing on `midProto` bumps `proto_epoch` while keeping `pObj`'s shape.
        const grandProto = { y: 10.5 };
        const midProto = Object.create(grandProto);
        const pObj = Object.create(midProto);
        pObj.x = 2.25;

        // Build `ovf` incrementally from `{}` so `x` and `y` live in true overflow storage (`PIC_OWN_OVERFLOW`).
        const ovf = {};
        ovf.p0 = 0; ovf.p1 = 1; ovf.p2 = 2; ovf.p3 = 3; ovf.p4 = 4; ovf.p5 = 5;
        ovf.p6 = 6; ovf.p7 = 7; ovf.p8 = 8; ovf.p9 = 9; ovf.p10 = 10; ovf.p11 = 11;
        ovf.p12 = 12; ovf.p13 = 13; ovf.x = 1.5; ovf.y = 2.5;
        // Same-property literal allocates inline slots (different inline_cap than `ovf`).
        const wideInline = { p0:0, p1:1, p2:2, p3:3, p4:4, p5:5, p6:6, p7:7, p8:8, p9:9, p10:10, p11:11, p12:12, p13:13, x: 3.5, y: 4.5 };

        const shapes = [
            { x: -0.0, y: -0.0 },
            { a: 1, x: NaN, y: 1 },
            { a: 1, b: 2, x: -7, y: 3 },
            { a: 1, b: 2, c: 3, x: 0.25, y: 0.75 },
            { a: 1, b: 2, c: 3, d: 4, x: 9, y: 10 },
            { a: 1, b: 2, c: 3, d: 4, e: 5, x: 11, y: 12 },
        ];

        const out = [];
        // Warm up + hit polymorphic, -0.0 preservation, NaN canonicalization, and >4-shape megamorphic fallback.
        for (let r = 0; r < 4; r++) {
            for (let i = 0; i < shapes.length; i++) {
                const v = sumNum(shapes[i]);
                if (r === 3) out.push(Object.is(v, -0.0) ? "-0" : String(v));
            }
        }
        // True overflow + inline capacity parity.
        for (let r = 0; r < 4; r++) {
            const v1 = sumOverflow(ovf);
            const v2 = sumOverflow(wideInline);
            if (r === 3) out.push(String(v1), String(v2));
        }
        // Warm PIC_PROTO_INLINE, then shadow on `midProto` to bump `proto_epoch`.
        for (let r = 0; r < 4; r++) readProto(pObj);
        out.push(String(readProto(pObj)));
        midProto.y = 20.5;
        out.push(String(readProto(pObj)));

        // Dedicated warmed own & prototype getter PICs must bail and execute side effects once per call.
        let gHits = 0;
        const gOwn = { y: 5 };
        Object.defineProperty(gOwn, "x", { get() { gHits++; return 3.5; } });
        const gProto = {};
        Object.defineProperty(gProto, "x", { get() { gHits += 10; return 4.5; } });
        const gChild = Object.create(gProto);
        gChild.y = 6;
        let gSum = 0;
        for (let r = 0; r < 4; r++) gSum += readGetterOwn(gOwn) + readGetterProto(gChild);
        out.push(String(gSum), String(gHits));

        // Dedicated warmed PIC_ABSENT + non-numeric fallback.
        const empty = { z: 1 };
        for (let r = 0; r < 4; r++) readAbsent(empty);
        out.push(String(readAbsent(empty)));
        out.push(String(sumNum({ x: "hi", y: "!" })));

        // Nested object chain (warmed repeatedly before bailout), warmed writeChild PutById receiver,
        // and non-object bailout.
        const box = { inner: { val: 3.5 }, arr: [4.25, 8.75], idx: 1 };
        for (let r = 0; r < 4; r++) {
            writeChild(box, 3.5 + r);
            nestedVal(box);
        }
        out.push(String(nestedVal(box)));
        try { nestedVal({ inner: null, arr: [1], idx: 0 }); out.push("no-throw"); } catch (e) { out.push("threw"); }

        // Branch, overwrite, and JLess compare.
        out.push(String(branchVal({ x: "keep" }, false)), String(branchVal({ x: 9.5 }, true)));
        out.push(String(overwriteVal({ x: "ignored" })));
        out.push(String(cmpVal({ x: 1.5 }, { x: 2.5 })), String(cmpVal({ x: "b" }, { x: "a" })));

        // Generic (unpack_sv) fast_leaf loads exercising the 4-entry inline PIC and fallback
        // loop for polymorphic shapes, true overflow, prototype + epoch invalidation, absent,
        // and getter.
        for (let r = 0; r < 4; r++) {
            for (let i = 0; i < 4; i++) readGen(shapes[i]);
            readGenOvf(ovf);
            readGenOvf(wideInline);
            readGenGetter(gOwn);
            readGenProto(pObj);
            readGenAbsent(empty);
        }
        out.push(String(readGen(shapes[2])), String(readGenOvf(ovf)), String(readGenOvf(wideInline)));
        out.push(String(readGenProto(pObj)), String(readGenAbsent(empty)));
        const gProto2 = { y: "old" };
        const gMid2 = Object.create(gProto2);
        const gObj2 = Object.create(gMid2);
        for (let r = 0; r < 4; r++) readGenProto(gObj2);
        out.push(String(readGenProto(gObj2)));
        gMid2.y = "new";
        out.push(String(readGenProto(gObj2)));
        out.push(String(readGenGetter(gOwn)), String(gHits));

        // fast_ctor fresh-field write followed by specialized numeric load, then bailout to framed
        // constructor on non-numeric string and side-effecting getter (must roll back nursery cleanly).
        let sLast = null;
        for (let r = 0; r < 4; r++) sLast = new Shift({ x: r + 1.5 });
        const sStr = new Shift({ x: "s" });
        const sGet = new Shift(gOwn);
        out.push(String(sLast.tag), String(sLast.x), String(sStr.tag), String(sStr.x), String(sGet.x), String(gHits));
        console.log(out.join("|"));
    "#;

    let ibc = compile_js(src);
    let c_src = ibex_aot::emit_c_module(&ibc).unwrap();
    let leaf_code: String = c_src
        .match_indices("_fast_leaf_")
        .map(|(i, _)| &c_src[i..(i + 2500).min(c_src.len())])
        .collect();
    assert!(
        leaf_code.contains("OFF_BD_VALUE") && leaf_code.contains("(_sv & STAG_MASK) != STAG_OBJECT"),
        "expected specialized numeric and object unpack inside emitted fast_leaf helpers"
    );

    let (interp_out, interp_fuel) = run_interpreted(&ibc);
    assert!(interp_out.starts_with("-0|NaN|"), "unexpected interp_out: {interp_out}");
    let dir = TempDir::new("fast_leaf_first_use");
    let bin = compile_resume_binary(&ibc, &dir);

    for (gc_stress, step) in [(false, None), (true, None), (false, Some(37u64))] {
        let mut cmd = Command::new(&bin);
        if let Some(s) = step {
            cmd.args(["--step-fuel", &s.to_string()]);
        }
        cmd.arg("--print-fuel");
        if gc_stress {
            cmd.env("IBEX_GC_STRESS", "1");
        }
        let out = cmd.output().unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "gc_stress={gc_stress} step={step:?}: {err}");
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), interp_out);
        if !gc_stress {
            let (spent, pauses) = parse_fuel_from_stderr(&err);
            assert_eq!(spent, interp_fuel, "fuel parity step={step:?}");
            if step.is_some() {
                assert!(pauses.unwrap_or(0) > 0, "stepped-fuel run should exercise at least one pause");
            }
        }
    }
}
