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

// @ref LLP 0001#8 — method streams stop before a failed row.
// Each write feeds the next row. Check a same-shape closure change, a hole, a getter, a setter
// and a frozen destination.
#[test]
fn method_streams_preserve_aliases_and_early_exits() {
    let src = r#"
        "use strict";
        function Box(value) { this.value = value; }
        function pull() { this.out.value = this.source.value; }
        function Step(source, out) { this.source = source; this.out = out; this.run = pull; }
        function Batch(rows) { this.rows = rows; }
        Batch.prototype.count = function () { return this.rows.length; };
        Batch.prototype.item = function (i) { return this.rows[i]; };
        function Plan(batch) { this.batch = batch; }
        Plan.prototype.start = function () {
            let i = 0;
            for (; i < this.batch.count(); ++i) {
                this.batch.item(i).run();
            }
            return i;
        };
        const rows = [], boxes = [new Box(31)];
        for (let i = 0; i < 45; ++i) {
            boxes.push(new Box(-i));
            rows.push(new Step(boxes[i], boxes[i+1]));
        }
        const plan = new Plan(new Batch(rows));
        if (plan.start() !== 45 || boxes[45].value !== 31) throw 1;
        let changes = 0;
        rows[24].run = function () { ++changes; this.out.value = 71; };
        boxes[0].value = 9;
        if (plan.start() !== 45 || changes !== 1 || boxes[24].value !== 9 || boxes[45].value !== 71)
            throw 2;
        rows[24].run = pull;
        const saved = rows[17];
        delete rows[17];
        let caught = false;
        boxes[0].value = 19;
        try { plan.start(); } catch (e) { caught = true; }
        if (!caught || boxes[17].value !== 19 || boxes[18].value !== 9) throw 3;
        rows[17] = saved;
        let setters = 0;
        rows[29].out = { set value(n) { setters += n; } };
        boxes[0].value = 7;
        if (plan.start() !== 45 || setters !== 7 || boxes[45].value !== 71) throw 4;
        let get = 0;
        rows[9].source = { get value() { ++get; return -0; } };
        if (plan.start() !== 45 || get !== 1 || !Object.is(boxes[29].value, -0)) throw 5;
        rows[9].source = boxes[9];
        rows[29].out = boxes[30];
        const ref = { label: "live" };
        boxes[0].value = ref;
        if (plan.start() !== 45 || boxes[45].value !== ref) throw 6;
        rows[33].out = Object.freeze(new Box(84));
        boxes[0].value = "ready";
        caught = false;
        try { plan.start(); } catch (e) { caught = true; }
        if (!caught || boxes[33].value !== "ready" || boxes[34].value !== ref) throw 7;
        globalThis.answer = 1;
    "#;
    super::check_stepped_scan(src, 1.0);
}

// @ref LLP 0001#8 — method streams stop before a failed row.
// Two independent inputs, a descending cursor, a read-only projection and a failed equality
// guard.
#[test]
fn method_streams_keep_array_guards_and_final_registers() {
    let src = r#"
        "use strict";
        function Input(items) { this.items = items; }
        Input.prototype.end = function () { return this.items.length; };
        Input.prototype.low = function () { return -1; };
        Input.prototype.at = function (index) { return this.items[index]; };
        function Copier(a, b) { this.a = a; this.b = b; }
        Copier.prototype.run = function () {
            let i = 0;
            for (; i < this.a.end(); ++i) {
                const cell = this.a.at(i);
                if (cell.active !== 5) break;
                this.b.at(i).v = cell.v;
            }
            return i;
        };
        Copier.prototype.reverse = function (i) {
            for (; this.a.low() < i; --i) {
                this.b.at(i).v = this.a.at(i).v;
            }
            return i;
        };
        Copier.prototype.last = function () {
            let i = 0, result = 0;
            for (; i < this.b.end(); ++i) result = this.b.at(i).v;
            return result;
        };
        const a = [], b = [];
        for (let i = 0; i < 51; ++i) {
            a.push({v:i, active:5});
            b.push({v:true});
        }
        const copier = new Copier(new Input(a), new Input(b));
        a[35].active = 6;
        if (copier.run() !== 35 || b[34].v !== 34 || b[35].v !== true) throw 1;
        if (copier.reverse(50) !== -1 || b[50].v !== 50 || copier.last() !== 50) throw 2;
        a[35].active = 5;
        a[16].v = 3.5;
        a[18].v = NaN;
        a[25].v = "ok";
        a[29].v = -0;
        a[39].v = null;
        a[41].v = undefined;
        if (copier.run() !== 51 || b[16].v !== 3.5 || !Number.isNaN(b[18].v) ||
            b[25].v !== "ok" || !Object.is(b[29].v, -0) || b[39].v !== null || b[41].v !== undefined) throw 3;
        let shadow = 0;
        Object.defineProperty(a, 27, {get() { ++shadow; return {v:101, active:5}; }});
        if (copier.run() !== 51 || shadow !== 1 || b[27].v !== 101) throw 4;
        globalThis.answer = 1;
    "#;
    super::check_stepped_scan(src, 1.0);
}

// @ref LLP 0001#8 — all stream addresses are proved before the first store.
// Overlap preserves source order, even for two views of the same buffer.
#[test]
fn numeric_streams_preserve_aliases_endianness_and_overrides() {
    let src = r#"
        "use strict";
        function write(v, n, offset) {
            for (let i = 0; i < n; ++i) {
                v.setUint16(offset + i * 4, (i & 3) === 0 ? 7 : 505, false);
                v.setUint16(offset + i * 4 + 2, (i * 13 + 9) & 255, true);
            }
        }
        function copy(v, out, little) {
            let j = 0;
            for (let i = 0; i < 40; ++i, j += 4) out[i] = v.getUint32(j, little);
            return j;
        }
        function conditional(v, n, limit) {
            for (let i = 0; i < n; ++i) {
                v.setUint16(i * 4, i, false);
                if (i < limit) v.setUint16(i * 4 + 2, i, true);
            }
        }

        const buffer = new ArrayBuffer(164), v = new DataView(buffer), out = new Uint32Array(40);
        write(v, 40, 0);
        if (copy(v, out, false) !== 160) throw 1;
        for (let i = 0; i < 40; ++i) {
            const expected = ((i % 4 === 0 ? 7 : 505) * 65536) + ((i * 13 + 9) % 256) * 256;
            if (out[i] !== expected) throw 2;
        }
        const first = v.getUint32(0, true), alias = new Uint32Array(buffer, 4, 40);
        copy(v, alias, true);
        if (alias[39] !== first) throw 3;
        let caught = false;
        try { write(v, 42, 0); } catch (e) { caught = e instanceof RangeError; }
        if (!caught || v.getUint16(160, false) !== 7) throw 4;
        conditional(v, 40, 11);
        if (v.getUint16(42, true) !== 10 || v.getUint16(46, true) !== 152) throw 5;
        let calls = 0;
        v.getUint32 = function (j) { ++calls; return j; };
        copy(v, out, true);
        if (calls !== 40 || out[39] !== 156) throw 6;
        globalThis.answer = 1;
    "#;
    super::check_stepped_scan(src, 1.0);
}

// @ref LLP 0001#8 — only the unobserved intermediate accumulator can be elided.
#[test]
fn string_sink_publishes_prefix_on_guard_exit_and_retains_old_values() {
    let src = r#"
        "use strict";
        function sink() {
            let text = "start";
            return {
                push(p) { if (p !== null) text += p; return true; },
                value() { return text; },
                capture(p) { text += p; return text; }
            };
        }
        function run(out, parts) {
            for (let i = 0; i < parts.length; ++i) out.push(parts[i]);
        }
        const out = sink(), parts = [];
        for (let i = 0; i < 120; ++i) parts.push("0123456789abcdef");
        run(out, parts);
        const saved = out.value();
        parts[24] = null;
        parts[59] = "😀";
        run(out, parts);
        if (saved !== "start" + "0123456789abcdef".repeat(120)) throw 1;
        const before = saved + parts.join("");
        if (out.value() !== before) throw 2;
        Object.defineProperty(parts, 13, { get() { out.capture("!"); throw "stop"; } });
        let caught = false;
        try { run(out, parts); } catch (e) { caught = e === "stop"; }
        if (!caught || out.value() !== before + parts.slice(0, 13).join("") + "!") throw 3;
        globalThis.answer = 1;
    "#;
    super::check_stepped_scan(src, 1.0);
}

// @ref LLP 0001#3.4 — every successful interpolation must preserve the
// last temporary. A miss must replay all observable coercions in order.
#[test]
fn string_additions_keep_left_association_and_getter_order() {
    let src = r#"
        "use strict";
        function label(head, row, tail) {
            return head + row.a + ":" + row.b + "-" + tail;
        }
        function render(a, b, c, d, e) { return a + b + c + d + e; }
        const row = {a: 23, b: -9};
        for (let i = 0; i < 32; ++i) {
            if (label("@", row, i) !== "@23:-9-" + i) throw 1;
            if (render("a", "b", "c", -0, i) !== "abc0" + i) throw 2;
        }
        if (render(1, 2, "z", -2147483648, 2147483647) !== "3z-21474836482147483647") throw 3;
        if (render("a", "\u03b2", "", null, -2.5) !== "a\u03b2null-2.5") throw 4;
        let order = "";
        Object.defineProperty(row, "a", {
            get() {
                order += "A";
                return {valueOf() { order += "B"; return 9; }};
            }
        });
        Object.defineProperty(row, "b", {
            get() { order += "C"; throw "stop"; }
        });
        let caught = false;
        try { label("!", row, 4); } catch (e) { caught = e === "stop"; }
        if (!caught || order !== "ABC") throw 5;
        globalThis.answer = 1;
    "#;
    super::check_stepped_scan(src, 1.0);
}

// @ref LLP 0001#3.4 — coincident keys require full comparison and duplicate
// literals resolve to the first case. Never coerce a non-string on a miss.
#[test]
fn string_tests_preserve_first_match_and_fallthrough() {
    let src = r#"
        "use strict";
        function tag(x) {
            switch (x) {
            case "aa": return 1;
            case "ab": return 2;
            case "bb": return 3;
            case "bc": return 4;
            case "ab": return 5;
            case "cat": return 6;
            case "dog": return 7;
            case "": return 8;
            case "xyz": return 9;
            default: return 0;
            }
        }
        const values = ["ax", "aa", "ab", "bb", "bc", "\u03b1", "cat", "dog", "", "xyz",
                        {toString() { throw 1; }}, null];
        let answer = 0;
        for (let i = 0; i < 6; ++i) {
            for (let j = 0; j < values.length; ++j) answer += tag(values[j]);
        }
        // Alternate phases to cover the group and ordinary dispatch after
        // early literal identity hits, with collisions on both sides.
        for (let i = 0; i < 65; ++i) answer += tag("zz");
        for (let i = 0; i < 70; ++i) answer += tag("aa");
        for (let j = 0; j < values.length; ++j) answer += tag(values[j]);
        globalThis.answer = answer;
    "#;
    super::check_stepped_scan(src, 350.0);
}
