/// Captures are loaded where they are read. Paths that skip a load, handlers, calls that collect
/// or pause, and loops must all still see them.
#[test]
fn aot_captures_loaded_at_use_parity_ubsan() {
    super::in_op::check_parity("lazy_captures", r##"
function scope(seed) {
    let count = 0, half = seed + 0.5;
    const name = "n" + seed, box = { v: seed }, big = 10n ** 20n, list = [seed, 2, 3], none = null;
    function bump(n) { count += n; return { junk: [n, name] }; }
    function thrower(x) { if (x % 3 === 0) throw new Error(name + x); return x; }
    function early(x) {
        if (x < 0) return "neg";
        if (x === 0) { bump(1); return name + half; }
        if (x & 1) { bump(2); box.v += x; return box.v + list[0]; }
        const other = x > 4 ? big + BigInt(x) : none;
        bump(x);
        return name + ":" + other + ":" + box.v + ":" + half;
    }
    function guarded(x) {
        let s = "";
        try {
            s += thrower(x);
            s += list.length;
        } catch (e) {
            bump(1);
            s += e.message + box.v + name;
        } finally {
            s += half;
        }
        return s + count;
    }
    function looped(x) {
        if (x > 5) return list.length + name.length;
        let s = 0;
        for (let i = 0; i < x; i++) { s += list[i % 3]; if (s > 9) bump(i); }
        return s + half + box.v + name;
    }
    function nested(x) {
        if (x < 2) return () => name + x;
        const inner = () => (x > 6 ? half : box.v) + name;
        return inner;
    }
    class Base { constructor(v) { this.v = v; } set half(x) { this.h = x + half; } }
    class Derived extends Base {
        constructor(x) { if (x > 7) x = list[1]; super(x); this.half = x; this.tag = name + box.v; }
    }
    // The interpreter does not charge the first run of a base class that only `super` reaches.
    new Base(0);
    function handed(x) {
        if (x < 1) return name;
        const d = new Derived(x);
        d.half = x;
        const all = Math.max(...list, x) + bump.apply(null, [1]).junk.length;
        return d.v + ":" + d.h + d.tag + all + half + name + thrower(1, ...list);
    }
    return { early, guarded, looped, nested, handed, read: () => count };
}
let out = "";
for (let r = 0; r < 3; r++) {
    const s = scope(r);
    for (let i = -1; i < 9; i++) out += [s.early(i), s.guarded(i), s.looped(i), s.nested(i)(), s.handed(i), s.read()].join() + "|";
}
print(out);
"##);
}
