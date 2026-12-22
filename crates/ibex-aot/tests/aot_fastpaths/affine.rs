use super::*;

#[test]
fn typed_reductions_keep_javascript_addition_order_across_chunks() {
    let ibc = compile_js(
        r#"
        function single(a, bias) {
            let total = 0;
            for (let i = 0; i < a.length; i++) total += a[i] * 1.25 + bias;
            return total;
        }
        function pair(a, b) {
            let total = 0;
            for (let i = 0; i < a.length; i++) total += a[i] * 1.25 + b[i];
            return total;
        }
        for (const n of [17, 256, 8192]) {
            const a = new Float64Array(n);
            const b = new Float32Array(n);
            for (let i = 0; i < n; i++) {
                a[i] = i % 4 === 0 ? 1e20 : i % 4 === 2 ? -1e20 : 1;
                b[i] = 0.375;
            }
            // Splitting the sum into lanes changes which small terms survive.
            a[0] = 0;
            print(single(a, 0.375), pair(a, b));
        }
        const sparse = new Float64Array(8192).fill(1);
        sparse[40] = 1e20;
        sparse[41] = -1e20;
        print(single(sparse, 0.375));
        "#,
    );
    check_stepped(&ibc, "ordered-typed-reductions", false);
}

#[test]
fn typed_transforms_preserve_views_registers_and_fuel() {
    let ibc = compile_js(
        r#"
        function blur(a, b, n) {
            for (let i = 1; i < n; i++) b[i] = .25*a[i-1] + .5*a[i] + .25*a[i+1];
        }
        function green(a, b, n) {
            for (let i = 0; i < n; i++) b[i] = a[3*i+1] * .5 + a[3*i+2];
        }
        function extremes(a, b, n) {
            for (let i = 2; i < n; i++) b[i] = a[8*i-16] + a[8*i+16];
        }
        function underflow(a, b, n) {
            for (let i = 0; i < n; i++) b[i] = a[i-1];
        }
        function overwritten(a, b, n) {
            for (let i = 0; i < n; i++) {
                let j = i+1;
                j = a[j];
                b[i] = a[j];
            }
        }
        function bits(dst, x, y, mask) {
            for (let i = 0; i < dst.length; i++) dst[i] = (x[i]^y[i]) & mask;
        }
        function flags(a, b, keep, tag) {
            const n = b.length;
            for (let i = 0; i < n; i++) b[i] = (a[i] & keep) | tag;
        }
        function carry(a, b) {
            let last = 3;
            for (let i = 0; i < a.length; i++) {
                last = last ^ a[i];
                b[i] = last & 255;
            }
            return last;
        }
        const out = [];
        function dump(a) { out.push(Array.prototype.join.call(a, ",")); }
        for (let n of [0, 1, 2, 7, 8, 13, 32, 63]) {
            let src = new Float32Array(n+3), dst = new Float32Array(n+2);
            for (let i = 0; i < src.length; i++) src[i] = i*i-9;
            blur(src, dst, n+1); dump(dst);
            // Ties, saturation, and output overlapping a later input.
            let bytes = new Uint8Array(3*n+1);
            for (let i = 0; i < bytes.length; i++) bytes[i] = i*3+2;
            let c = new Uint8ClampedArray(n);
            green(bytes, c, n); dump(c);
            green(bytes, new Uint8ClampedArray(bytes.buffer, n, n), n); dump(bytes);
            let a = new Int32Array(n+1);
            for (let i = 0; i < a.length; i++) a[i] = 0x7fffffff + i*7;
            let f = a.subarray(0,n), g = a.subarray(1);
            bits(g, f, g, 0xffffffff); dump(a);
            let u = new Uint32Array(a.buffer);
            flags(u, u, 0xf0ff00ff, 0x80000000); dump(u);
            out.push(carry(a,a)); dump(a);
        }
        const f = new Float32Array([0,1,2,3,4,Infinity,NaN,-0,8,9]);
        const small = new Float32Array(6);
        blur(f, small, 6); dump(small);
        blur(f, f, 9); dump(f);
        blur(f, f.subarray(1), 8); dump(f);
        blur(f, small, 8); dump(small);
        blur(f, small, 5.5); dump(small);
        const edge = new Float32Array([1,2,3,4,5,6]);
        blur(edge, small, 6); dump(small);
        blur(edge.subarray(0,3), small, 6); dump(small);
        blur(new Float32Array([-0,-0,-0,-0]), small, 3);
        out.push(Object.is(small[1], -0));
        const wide = new Float32Array(57);
        wide[0] = 3; wide[56] = 9;
        extremes(wide, small, 6); dump(small);
        extremes(wide.subarray(0, 48), small, 6); dump(small);
        underflow(f, small, 6); dump(small);
        overwritten(new Float32Array([0,3,1,2,4,0,1]), small, 6); dump(small);
        const words = new Int32Array([-1,0,-2147483648,2147483647,1234,2048]);
        for (let mask of [0xffffffff,NaN,Infinity,-3.75,1e25,0x80000000]) {
            const w = new Int32Array(6);
            bits(w, words, words.subarray(1), mask); dump(w);
            bits(w, words, w, mask); dump(w);
            flags(words, w, mask, 0x80000000); dump(w);
        }
        bits(small, words, f, -1); dump(small);
        const narrow = new Uint8Array([0,1,2,3,254,255]);
        bits(narrow, narrow, new Uint8Array(6), 0x81); dump(narrow);
        const ab = new ArrayBuffer(64, {maxByteLength:128});
        const fv = new Float32Array(ab);
        fv[2] = 12;
        blur(fv, small, 5); dump(small);
        ab.resize(8); blur(fv, small, 5); dump(small);
        ab.transfer(); blur(fv, small, 5); dump(small);
        print(out.join("|"));
        "#,
    );
    let c = ibex_aot::emit_c_module(&ibc).unwrap();
    // Overwritten indices and carried bits must stay on the ordinary path.
    assert_eq!(c.matches("affine typed reads").count(), 4);
    assert_eq!(c.matches("bitwise typed transform").count(), 2);
    check_stepped(&ibc, "typed-transforms", true);
}

#[test]
fn affine_stores_match_interpreter_bits_across_chunks() {
    let ibc = compile_js(
        r#"
        function average(a, b, n) {
            for (let i = 0; i < n; i++) b[i] = (a[2*i] + a[2*i+1]) * .5;
        }
        function shift(a, b, n, x) {
            for (let i = 0; i < n; i++) b[i] = a[2*i+1] + x;
        }
        function scale(a, b, n) {
            for (let i = 0; i < n; i++) b[i] = a[2*i] * 1.0000000000000002;
        }
        function dump(x) { print(Array.prototype.join.call(x, ",")); }
        const n = 67, words = new Uint32Array(2*n);
        const src = new Float32Array(words.buffer), dst = new Float32Array(n);
        const bits = new Uint32Array(dst.buffer);
        // Rotate through vector lanes and the scalar tail. Include NaN payloads,
        // signed zeros, subnormals, infinities and both signs of FLT_MAX.
        const cases = [0x7f7fffff,0xff7fffff,0x7f800000,0xff800000,0x7fc12345,
                       0xff800001,0x80000000,0,1,2,0x80000001];
        for (let j = 0; j < cases.length; j++) {
            for (let i = 0; i < n; i++) {
                words[2*i] = cases[(i+j)%cases.length];
                words[2*i+1] = cases[(i+j+1)%cases.length];
            }
            average(src,dst,n); dump(bits);
            scale(src,dst,n); dump(bits);
        }
        const mid = 2**128 - 2**103, ulp = 2**75;
        const zeros = new Float32Array(2*n);
        for (let x of [mid-ulp,mid,mid+ulp,-mid+ulp,-mid,-mid-ulp,NaN,1e300]) {
            shift(zeros,dst,n,x); dump(bits);
        }

        const buf = new ArrayBuffer(3*n);
        const input = new Uint8Array(buf,0,2*n);
        const out = new Uint8ClampedArray(buf,2*n,n);
        let step = 2**-53;
        for (let k = 0; k < 256; k++) {
            if (k && (k & (k-1)) == 0) step *= 2;
            for (let x of [k+.5-step, k+.5, k+.5+step]) {
                shift(input,out,n,x);
                dump(out);
            }
        }
        for (let i = 0; i < input.length; i++) input[i] = i*29;
        for (let x of [NaN,Infinity,-Infinity,-16.5,127.5]) {
            shift(input,out,n,x); dump(out);
        }
        shift(input,new Uint8ClampedArray(buf,39,n),n,.5); dump(input);
        "#,
    );
    let c = ibex_aot::emit_c_module(&ibc).unwrap();
    assert!(c.contains("float _tv = isnan("));
    assert!(c.contains("const uint8_t *restrict _tdp_"));
    assert!(c.contains("(_v + 0x1p52) - 0x1p52"));
    // Standalone loop fragments have no enclosing module to emit private C helpers.
    let view = ibex_bc::verify_module_header(&ibc).unwrap();
    let mut fragment = String::new();
    for id in 0..view.header.num_functions {
        let fa = ibex_aot::analyze::analyze_function(&view, id).unwrap();
        for (i, inst) in fa.insts.iter().enumerate() {
            if let Some(cl) = fa.counted_loops.get(&inst.pc) {
                ibex_aot::loop_opt::emit_counted_loop(
                    &mut fragment, &view, &fa.insts, cl, fa.live_in[i],
                    usize::from(fa.meta.num_regs), false, "standalone", &[],
                );
            }
        }
    }
    assert!(fragment.contains("affine typed reads"));
    assert!(!fragment.contains("standalone_clamp_"));
    // UBSan uses -O0. Also exercise the real optimized conversions.
    for sanitizer in [false, true] {
        check_stepped(&ibc, "affine-stores", sanitizer);
    }
    let copy = compile_js(
        "function alpha(src, dst, n) { for (let i=0; i<n; i++) dst[i] = src[4*i+3]; }",
    );
    let c = ibex_aot::emit_c_module(&copy).unwrap();
    assert!(c.contains("affine typed reads"));
    assert!(!c.contains("float _tv = isnan("));
    assert!(!c.contains("const uint8_t *restrict _tdp_"));
}

#[test]
fn typed_word_arithmetic_matches_interpreter_across_chunk_exits() {
    let mut source = String::from(
        r#"
        const out = [];
        function run(f) {
            for (let T of [Int32Array, Uint32Array, Float64Array]) {
                let a = new T([0, -0, -1, 2147483647, -2147483648, 4294967295, 1, 7, 42]);
                let b = new T([31, 32, -1, 0, 2147483647, 4294967295, 33, 2, 1]);
                for (let k of [NaN, -0, Infinity, -3.75, 1e25, 32, 63]) {
                    let c = new T(a.length);
                    f(a,b,c,k);
                    out.push(c.join(","), Object.is(c[0], -0));
                }
                f(a,b,a,1);
                out.push(a.join(","));
                f(a,b,a.subarray(1),-33);
                out.push(a.join(","));
            }
        }
        "#,
    );
    // Vary both the data and count expressions with a reproducible seed.
    let mut seed = 0x72a1_u32;
    for i in 0..9 {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        let shift = ["<<", ">>", ">>>"][i % 3];
        let immediate = (seed % 64).to_string();
        let count = ["k", "b[j]", &immediate][i / 3];
        let op = if seed & 1 == 0 { "+" } else { "-" };
        source.push_str(&format!(
            "function f{i}(a,b,c,k) {{ for(let j=0;j<c.length;j++) c[j]=((a[j]{op}b[j]) {shift} {count}) ^ a[j]; }} run(f{i});\n"
        ));
    }
    let mut add_case = |name: &str, body: &str, expected: bool| {
        let function = format!("function {name}(a,b,c,k){{for(let j=0;j<c.length;j++){{{body}}}}}");
        let c = ibex_aot::emit_c_module(&compile_js(&function)).unwrap();
        assert_eq!(c.contains("bitwise typed transform"), expected, "{name}");
        source.push_str(&format!("{function} run({name});\n"));
    };
    // With two UINT32_MAX inputs the odd addend rounds after 21 doublings.
    for count in [20, 21] {
        let body = format!("let x=a[j];{}c[j]=(x+b[j])|0;", "x=x+x;".repeat(count));
        add_case(&format!("wide{count}"), &body, count == 20);
    }
    add_case("fractional", "c[j]=(a[j]+k)|0;", false);
    add_case("rounded", "c[j]=(a[j]*b[j])>>>0;", false);
    add_case("sum", "c[j]=a[j]+b[j];", true);
    add_case("invert", "c[j]=(~a[j]&-2)&65535;", true);
    source.push_str("print(out.join('|'));");
    let ibc = compile_js(&source);
    let c = ibex_aot::emit_c_module(&ibc).unwrap();
    assert_eq!(c.matches("bitwise typed transform").count(), 12);
    check_stepped(&ibc, "typed-words", true);
}

#[test]
fn dense_word_loops_restore_the_last_completed_iteration() {
    let ibc = compile_js(
        r#"
        function mix(a,b,i,j,n,k,c) {
            while (--n >= 0) {
                let p = (a[i++] & 4095) * k + b[j] + c;
                c = p >>> 12;
                b[j++] = p & 4095;
            }
            return [i,j,n,c,b.join(",")].join("/");
        }
        // Exactly INT32_MAX is safe even for signed right shift.
        function edge(a,i,n) {
            while (--n >= 0) {
                let x = (a[i] & 1) * 2147483647;
                a[i++] = x >> 31;
            }
            return a.join(",");
        }
        let out = [];
        for (let x of [0,268435455,268435456,-1,-0,1.5,NaN,Infinity]) {
            for (let k of [65535,65536,-1,1.25]) {
                let a = [4095,3,7,9,13,19];
                let b = [1,2,x,4,5,6];
                out.push(mix(a,b,0,0,6,k,1073741823));
            }
        }
        let a = [4095,3,7,9,13,19];
        out.push(mix(a,a,0,1,5,2017,4));
        out.push(mix(a,a,1,0,5,2017,1073741824));
        out.push(edge(a,0,6));
        // A guaranteed double backing. A miss in the second read must not
        // advance either cursor or overwrite the carry for that iteration.
        for (let bad of [0,1,3,5]) {
            let b = new Float64Array([1,2,3,4,5,6]);
            b[bad] = -100000.5;
            out.push(mix(a,b,0,0,6,9,0));
        }
        print(out.join("|"));
        "#,
    );
    let c = ibex_aot::emit_c_module(&ibc).unwrap();
    assert_eq!(c.matches("bounded integer arithmetic").count(), 2);
    check_stepped(&ibc, "dense-words", true);
}

#[test]
fn dense_word_loops_reject_overflow_and_non_inductive_carries() {
    for expr in [
        "((a[i] & 3) * 1073741824) >> 31",
        "(((a[i] & 1) * 2) << 30) >> 31",
        "((a[i] & 1) * 3 >> 1) + c",
        "((a[i] & 1) * 3 >> 1) + i",
    ] {
        let ibc = compile_js(&format!(
            "function f(a,i,n,c) {{ while (--n >= 0) {{ c = {expr}; a[i++] = c; }} return c; }}
             print(f([3,1,2],0,3,1073741823));"
        ));
        let c = ibex_aot::emit_c_module(&ibc).unwrap();
        assert!(c.contains("unit-stride affine array loop"), "{expr}");
        assert!(!c.contains("bounded integer arithmetic"), "{expr}");
    }
}

#[test]
fn dense_word_loops_do_not_narrow_the_trip_limit() {
    let ibc = compile_js(
        r#"
        function scale(a,i,n,k,c) {
            n = n | 0;
            for (let t = 0; t < n; t++) {
                let p = (a[i] & 4095) * k + c;
                c = p >>> 12;
                a[i++] = p & 4095;
            }
            return [i,c,a[0],a[1],a[n-1]].join(",");
        }
        let d = new Float64Array(65537);
        d[0] = 4095; d[1] = -9; d[65536] = 5;
        print(scale(d,0,d.length,17,7));
        "#,
    );
    let c = ibex_aot::emit_c_module(&ibc).unwrap();
    let chunk = c.split_once("bounded integer arithmetic").unwrap().1;
    let guards = chunk.split_once("for (; _i < _count;").unwrap().0;
    assert_eq!(guards.matches("65535.0").count(), 1);
    check_stepped(&ibc, "dense-word-limit", true);
}

#[test]
fn dense_word_stores_stop_before_holes_and_unencodable_results() {
    let ibc = compile_js(
        r#"
        function scale(a,b,i,j,n,c) {
            while (--n >= 0) {
                let p = (a[i++] & 16383) * 32768 + c;
                c = p >>> 15;
                b[j++] = p;
            }
            return [i,j,c,b.join(",")].join("/");
        }
        let hits = 0;
        let proto = Object.create(Array.prototype);
        Object.defineProperty(proto, 3, {
            set(v) { hits += v; },
            get() { return 73; }
        });
        for (let x of [3,8192,-1,1.5,undefined]) {
            let a = new Array(6), b = new Array(6);
            for (let i=0; i<6; i++) { a[i] = i+1; b[i] = 0; }
            a[2] = x;
            print(scale(a,b,0,0,6,9));
            delete b[3];
            Object.setPrototypeOf(b,proto);
            print(scale(a,b,0,0,6,9),hits);
            print(scale(a,a,0,1,5,7));
        }
        "#,
    );
    let c = ibex_aot::emit_c_module(&ibc).unwrap();
    let chunk = c.split_once("bounded integer arithmetic").unwrap().1;
    let words = chunk.split_once("} while (0);").unwrap().0;
    assert!(words.contains("old == SV_EMPTY"));
    assert!(words.contains("<< 3) | STAG_SMI"));
    check_stepped(&ibc, "dense-word-stores", true);
}

#[test]
fn split_products_keep_exact_carries_and_resume_before_a_miss() {
    let ibc = compile_js(
        r#"
        function scale(a,b,i,j,n,k,c) {
            while (--n >= 0) {
                let x = a[i++];
                let p = (x & 4095) * k + c;
                c = (p >>> 12) + (x >> 12) * k;
                b[j++] = p & 4095;
            }
            return [i,j,n,c,b.join(",")].join("/");
        }
        function accumulate(a,b,i,j,n,l,h,c) {
            while (--n >= 0) {
                let lo = a[i] & 16383, hi = a[i++] >>> 14;
                let mid = lo * h + hi * l;
                let p = lo * l + ((mid & 16383) << 14) + b[j] + c;
                c = (p >> 28) + (mid >>> 14) + hi * h;
                b[j++] = p & 268435455;
            }
            return [i,j,c,b.join(",")].join("/");
        }
        let digits = [268435455,268435454,1,7,9,13];
        print(accumulate(digits,digits,0,1,5,16383,16383,1073741823));
        // The joined value approaches 2^61. A double would lose low bits.
        function wide(a,i,n,c) {
            while (--n >= 0) {
                let x = a[i];
                let p = x + c;
                c = (p >> 31) + x * 2 + x * 2;
                a[i++] = p & 2147483647;
            }
            return [i,c,a.join(",")].join("/");
        }
        for (let x of [268435455,268435456,-0,-1,0.5,NaN,Infinity]) {
            for (let k of [8191,8192,-1,-0,1.25]) {
                let a = new Float64Array([268435455,4096,x,7,9,13]);
                let b = [0,1,2,3,4,5];
                print(scale(a,b,0,0,6,k,1073741823));
                print(scale(a,a,1,0,5,k,7));
                print(scale(b,b,0,1,5,k,1073741824));
            }
        }
        print(wide(new Float64Array([268435455,1,7]),0,3,2));
        print(wide([3,268435455,1,7],0,4,0));
        "#,
    );
    let c = ibex_aot::emit_c_module(&ibc).unwrap();
    assert_eq!(c.matches("uint64_t _joined").count(), 3);
    check_stepped(&ibc, "split-product", true);
}

#[test]
fn split_products_require_exact_quotient_cancellation() {
    for (shift, high, mask) in [
        (11, "x >> 12", 4095),
        (12, "x >> 13", 4095),
        (12, "x >> 12", 4094),
        (12, "b[j] >> 12", 4095),
    ] {
        let ibc = compile_js(&format!(
            "function scale(a,b,i,j,n,k,c) {{
                while (--n >= 0) {{
                    let x = a[i++];
                    let p = (x & 4095) * k + c;
                    c = (p >>> {shift}) + ({high}) * k;
                    b[j++] = p & {mask};
                }}
                return c;
            }}
            print(scale([1,2],[3,4],0,0,2,3,4));"
        ));
        let c = ibex_aot::emit_c_module(&ibc).unwrap();
        assert!(c.contains("bounded integer arithmetic"));
        assert!(!c.contains("_joined"));
    }
}

#[test]
fn frame_free_countdown_resumes_after_the_last_store() {
    let ibc = compile_js(
        r#"
        function scale(a,b,i,j,n,k,c) {
            while (--n >= 0) {
                let x = a[i++];
                let p = (x & 4095) * k + b[j] + c;
                c = (p >>> 12) + (x >> 12) * k;
                b[j++] = p & 4095;
            }
            return c;
        }
        function other(a,b,i,j,n,k,c) { return -1; }
        function run(f,a,b,n) {
            try { print(f(a,b,0,1,n,7,3), b.join(",")); }
            catch (e) { print(e, b.join(",")); }
        }
        let seed=7123;
        for (let t=0;t<80;t++) {
            let a=new Array(9), b=new Array(9);
            for (let i=0;i<9;i++) {
                seed=(seed*16807)%2147483647;
                a[i]=seed&65535; b[i]=i;
            }
            if (t%3===0) a[t%8]=-1;
            if (t%5===0) delete b[t%8+1];
            run(t%11===0?other:scale,a,t%2?a:b,t%9);
        }
        function transform(i,k,b,j,c,n) {
            let a=this.values, out=b.values;
            let factor=k&4095;
            while (--n >= 0) {
                let x=a[i++];
                let p=(x&4095)*factor + out[j] + c;
                c=(p>>>12)+(x>>12)*factor;
                out[j++]=p&4095;
            }
            return c;
        }
        let src={values:[1,2,-3,4],transform};
        let dst={values:[0,1,2,3]};
        for (let t=0;t<3;t++) print(src.transform(0,7,dst,0,3,4),dst.values.join(","));
        let hits=0;
        let accessor={get values(){ hits++; return dst.values; }};
        print(src.transform(0,7,accessor,0,3,4),hits);
        let bad = {valueOf(){ throw "conversion"; }};
        run(scale,[5,6,bad,8],[0,1,2,3,4],4);
        run(scale,new Float64Array([1,2,3.5,4]),[0,1,2,3,4],4);
        run(scale,[5,6,7,8],Object.freeze([0,1,2,3,4]),4);
        "#,
    );
    let c = ibex_aot::emit_c_module(&ibc).unwrap();
    let helpers = c
        .lines()
        .filter(|line| line.starts_with("static inline") && line.contains("_word_call_"));
    assert_eq!(helpers.count(), 2);
    assert!(c.contains("if (_word == 1)"));
    check_stepped(&ibc, "word-call", true);
}

#[test]
fn countdown_prefix_cannot_snapshot_a_carried_argument() {
    let ibc = compile_js(
        r#"
        function scale(a,b,i,j,n,k,c) {
            let x = c & 4095;
            while (--n >= 0) {
                let p = (a[i++] & 4095) * x + c;
                c = p >>> 12;
                b[j++] = p & 4095;
            }
            return c;
        }
        print(scale([1,2],[3,4],0,0,2,3,4));
        "#,
    );
    assert!(
        !ibex_aot::emit_c_module(&ibc)
            .unwrap()
            .contains("_word_call_")
    );
}
