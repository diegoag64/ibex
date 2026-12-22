use super::{VmConfig, run_configured, run_metered};

#[test]
fn consecutive_dataview_reads_follow_live_methods_and_view_bounds() {
    let src = r#"
        function row(d, i, little) {
            const p = +i;
            let a = d.getInt16(p, little);
            let b = d.getUint32(p + 2, little);
            let c = d.getFloat32(p + 6, little);
            let e = d.getFloat64(p + 10, little);
            return [a, b, Object.is(c, -0) ? '-0' : c, typeof e, e].join(',');
        }
        const d = new DataView(new ArrayBuffer(24), 1, 18);
        d.setInt16(0, -2, true);
        d.setInt32(2, -1, false);
        d.setFloat32(6, -0, true);
        d.setUint32(10, 8, true);
        d.setUint32(14, 0x7ffb0000, true);
        for (let i = 0; i < 8; i++) row(d,0,true);
        const out = [row(d,0,true)];
        try { row(d,1,true); } catch(e) { out.push(e.name); }
        d.setFloat64(10, 1.25, false);
        d.setFloat32(6, -1.75, false);
        out.push(row(d,0.5,false));
        if (!Object.isFrozen(DataView.prototype)) {
            let count = 0;
            DataView.prototype.getUint32 = DataView.prototype.getInt32;
            out.push(row(d,0,false));
            Object.defineProperty(DataView.prototype, "getFloat32", {get(){
                count++;
                return function(i) { count++; return this.getInt8(i); };
            }});
            out.push(row(d,0,false),count);
            Object.defineProperty(d, "getUint32", {get(){ throw count; }});
            try { row(d,0,true); } catch(e) { out.push(e,count); }
        }
        globalThis.__out = out.join("/");
    "#;
    for lockdown in [true, false] {
        let run = |stress, grant| {
            run_configured(
                src,
                stress,
                grant,
                VmConfig {
                    lockdown,
                    ..Default::default()
                },
            )
        };
        let reference = run(true, None);
        let suffix = if lockdown {
            ""
        } else {
            "/-257,-1,-1.75,number,1.25/-257,-1,-65,number,1.25/2/2/2"
        };
        assert_eq!(
            reference.0,
            format!(
                "-2,4294967295,-0,number,NaN/RangeError/-257,4294967295,-1.75,number,1.25{suffix}"
            )
        );
        for grant in [None, Some(1), Some(7)] {
            assert_eq!(run(false, grant), reference);
        }
    }
}

#[test]
fn typed_filters_preserve_aliases_and_running_sums_across_fuel_grants() {
    let src = r#"
        function select(tags, values, n, floor, mask, out) {
            let j = 0, cap = out.length;
            for (let i = 0; i < n; i++) {
                if (tags[i * 3 + 1] !== 0 && values[i * 2] >= floor &&
                        ((1 << tags[i * 3 + 2]) & mask) !== 0) {
                    if (j < cap) { out[j] = i; j++; }
                }
            }
            return j;
        }
        function totals(a, n) {
            let sum = 0, running = 0;
            for (let i = 0; i < n; i++) { sum += a[i]; running += sum; }
            return sum + ':' + running;
        }
        function shifted(a, i) { return a[(i << 1) + 1]; }
        const rows = 287;
        const t = new Uint16Array(rows * 3 + 4).subarray(4);
        const v = new Float64Array(rows * 2 + 1).subarray(1);
        for (let i = 0; i < rows; i++) {
            t[i * 3 + 1] = i % 5;
            t[i * 3 + 2] = i % 37;
            v[i * 2] = i % 17 ? i : NaN;
        }
        const result = new Uint32Array(24);
        const out = [select(t, v, rows, 42, 0x80001001, result), result.join(',')];
        const cuts = t.subarray(6, 13);
        out.push(select(t, v, rows, 0, -1, cuts), cuts.join(','));
        out.push(totals(t, rows * 3), totals(t, t.length + 1));
        out.push(totals([1, 'a', 3], 3), totals(new Float32Array([1.5, 0.5, -1]), 3));
        out.push(shifted(t, 2), shifted({get 5() {return 41;}}, 2.75));
        let calls = 0;
        const limit = { valueOf() { if (++calls === 2) throw 'stop'; return 5; } };
        try { select(t, v, rows, limit, -1, result); } catch (e) { out.push(e, calls); }
        globalThis.__out = out.join('/');
    "#;
    let reference = run_metered(src, true, None);
    assert_eq!(
        reference.0,
        concat!(
            "20/49,69,74,86,106,111,123,142,143,148,179,197,216,217,222,234,253,254,259,271,0,0,0,0/",
            "7/1,2,3,4,6,7,8/5632:2385625/NaN:NaN/1a3:11a1a3/1:4.5/1/41/stop/2"
        )
    );
    for grant in [None, Some(1), Some(7), Some(257)] {
        assert_eq!(run_metered(src, false, grant), reference);
    }
}

#[test]
fn scaled_indices_preserve_view_offsets_and_fall_back_at_the_live_read() {
    let src = r#"
        "use strict";
        function fields(view, row) {
            const index = +row;
            const first = view[index * 2];
            const second = view[index * 4 + 1];
            return [Object.is(first, -0) ? '-0' : first, second, index * 2 - 1].join(',');
        }
        const a = new Float64Array([9, -0, 1, NaN, 3, 4]).subarray(1);
        let out = [];
        for (let i = 0; i < 2; i++) out.push(fields(a, i));
        out.push(fields(a, -0), fields(a, 0.5), fields(a, 2), fields(a, 2147483648), fields(a, Infinity));
        const obj = { get 4() { this[9] = 13; return 42; }, get 6() { throw 'get'; } };
        out.push(fields(obj, 2));
        try { fields(obj, 3); } catch (e) { out.push(e); }
        if (typeof a.buffer.transfer === 'function') {
            a.buffer.transfer();
            out.push(fields(a, 0));
        }
        globalThis.__out = out.join('/');
    "#;
    let reference = run_metered(src, true, None);
    assert_eq!(
        reference.0,
        "-0,1,-1/NaN,,1/-0,1,-1/1,3,0/4,,3/,,4294967295/,,Infinity/42,13,3/get/,,-1"
    );
    for grant in [None, Some(1), Some(7)] {
        assert_eq!(run_metered(src, false, grant), reference);
    }
}

#[test]
fn integer_filter_truth_tests_preserve_nan_and_mask_polarity() {
    let src = r#"
        function keep(a, n, mask) {
            let k = 0;
            for (let i = 0; i < n; ++i) {
                if (a[i] && ((1 << a[i]) & mask)) k++;
            }
            return k;
        }
        function zero(a, n) {
            let k = 0;
            for (let i = 0; i < n; ++i) if (!a[i]) k++;
            return k;
        }
        const words = new Int32Array(1028);
        const floats = new Float64Array(1028);
        for (let i = 0; i < 1028; ++i) {
            words[i] = i % 4 - 1;
            floats[i] = i % 4 ? words[i] : NaN;
        }
        const mask = (1 << 31) | 3;
        globalThis.__out = [keep(words, 1028, mask), zero(words, 1028),
                            keep(floats, 1028, mask), zero(floats, 1028)].join(':');
    "#;
    let reference = run_metered(src, true, None);
    assert_eq!(reference.0, "514:257:257:514");
    for grant in [None, Some(1), Some(7), Some(257)] {
        assert_eq!(run_metered(src, false, grant), reference);
    }
}

#[test]
fn dataview_truth_choices_use_number_truthiness_and_keep_store_order() {
    let src = r#"
        const n = 1024, input = new DataView(new ArrayBuffer(n * 8));
        const output = new DataView(new ArrayBuffer(n * 2));
        for (let i = 0; i < n; ++i)
            input.setFloat64(i * 8, [NaN, -0, 0, -1, Infinity, 2, -Infinity, 0.5][i & 7], true);
        function copy(a, b, n) {
            for (let i = 0; i < n; ++i) {
                b.setUint8(i * 2, a.getFloat64(i * 8, true) ? 9 : 2);
                b.setUint8(i * 2 + 1, !a.getFloat64(i * 8, true) ? 8 : 1);
            }
        }
        copy(input, output, n);
        let total = 0;
        for (let i = 0; i < n; i++) {
            if (output.getUint8(i * 2) !== ((i & 7) < 3 ? 2 : 9)) throw 1;
            total += output.getUint8(i * 2 + 1);
        }
        globalThis.__out = total;
    "#;
    let reference = run_metered(src, true, None);
    assert_eq!(reference.0, "3712");
    for grant in [None, Some(1), Some(7), Some(257)] {
        assert_eq!(run_metered(src, false, grant), reference);
    }
}
