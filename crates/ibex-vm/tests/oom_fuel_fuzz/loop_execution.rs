// @ref LLP 0001#8 — compare cached integer execution with ordinary array reads.
#[test]
fn typed_integer_groups_preserve_partial_updates_and_budget_boundaries() {
    let src = r#"
        "use strict";

        function update(a, end, q) {
            let best = -1, at = -1, i = 0;
            let x = 0, y = 0, z = 0, u = 0, v = 0, t = 0, s = 0;
            for (; i < end;) {
                const k = (i + 3) & 15;
                const item = a[k];
                x = (item >>> 5) | (item << 13);
                y = (item >>> 14) | (item << 18);
                const second = a[(i + 5) & 15];
                x = (x + second) << 0;
                y = (y ^ (second >>> 3)) << 0;
                z = (x & t) ^ y;
                if (best < z) {
                    best = z;
                    at = k;
                }
                u = v;
                v = s;
                s = t;
                t = (t + z) << 0;
                q = q + 7;
                a[(i + 1) & 15] = (s + q) << 0;
                i++;
            }
            return [i, q, x, y, z, u, v, s, t, best, at].join();
        }

        function scan(a, n, k, q) {
            let best = 0, at = -1, i = 0;
            for (; i < n;) {
                const index = (k + i) & 63;
                const score = (q - a[index]) & 32767;
                if (best < score) {
                    best = score;
                    at = index;
                }
                i++;
            }
            return [i, best, at].join();
        }

        // The long loop can leave after an inexact sum. Its typed writes and all
        // preceding temporary register values must agree with the ordinary path.
        for (const initial of [13, 9007199254740950, -0, 0.25]) {
            const ints = new Int32Array(16), numbers = [];
            for (let i = 0; i < 16; ++i) ints[i] = numbers[i] = (i * 73817647) ^ -900000000;
            if (update(ints, 43, initial) !== update(numbers, 43, initial)) throw 1;
            if (ints.join() !== numbers.join()) throw 2;
        }

        // Exercise both arms of the short forward jump and a bounds miss after
        // several successful iterations.
        for (const n of [17, 64]) {
            const shorts = new Uint16Array(n), numbers = [];
            for (let i = 0; i < n; ++i) shorts[i] = numbers[i] = (i * 9173) & 65535;
            if (scan(shorts, 89, 2, 500) !== scan(numbers, 89, 2, 500)) throw 3;
        }
        globalThis.answer = 1;
    "#;
    super::check_stepped_scan(src, 1.0);
}

// @ref LLP 0001#8 — method guards, terminal effects and comparison crossings.
#[test]
fn method_loops_preserve_aliases_and_pause_boundaries() {
    let src = r#"
        "use strict";
        function Feed(rows) { this.rows = rows; this.active = rows.length; }
        Feed.prototype.count = function () { return this.active; };
        Feed.prototype.at = function (i) { return this.rows[i]; };
        function Copy(feed) { this.feed = feed; }
        Copy.prototype.apply = function () {
            let i = 0;
            for (; i < this.feed.count(); ++i) {
                const row = this.feed.at(i);
                row.into.active = row.read();
            }
            return i;
        };
        function Entry(dest, n) { this.into = dest; this.a = n; this.b = n + 1; }
        Entry.prototype.read = function () { return this.a < 15 ? this.a : this.b; };
        const rows = [], feed = new Feed(rows), other = new Feed([]), copy = new Copy(feed);
        for (let i = 0; i < 52; ++i) rows.push(new Entry(other, i));
        feed.active = rows.length;
        if (copy.apply() !== 52 || other.active !== 52) throw 1;
        rows[17].into = feed;
        rows[17].b = 31;
        if (copy.apply() !== 31 || other.active !== 31) throw 2;
        let seen = 0;
        rows[9].into = { set active(n) { seen += n; } };
        rows[23].read = function () { ++seen; return 41; };
        if (copy.apply() !== 31 || seen !== 10) throw 3;
        rows[14].into = Object.freeze({ active: 0 });
        let caught = false;
        try { copy.apply(); } catch (e) { caught = true; }
        if (!caught || seen !== 19 || other.active !== 13) throw 4;

        const check = { enabled() { return false; } };
        function walk(test, lo, hi) {
            let a = 50, b = 51, p = 0, q = 0, t = 0;
            for (;;) {
                if (a <= lo && b >= hi) break;
                const optional = test.enabled();
                if (optional && !p) break;
                const before = a > lo && a > 4;
                const after = b < hi && b < 92;
                if (!before && after) ++q;
                if (before && !after) ++p;
                if (a > lo) --a;
                if (b < hi) ++b;
                if (a === 7 || b === 75) ++t;
                if (a === 18 && b === 83) ++t;
                if (t > 12) break;
            }
            return [a, b, p, q, t].join(",");
        }
        if (walk(check, 0, 100) !== "0,100,5,0,3") throw 5;
        if (walk(check, 28, 94) !== "28,94,0,19,1") throw 6;
        globalThis.answer = 1;
    "#;
    super::check_stepped_scan(src, 1.0);
}
