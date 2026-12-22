/// One-compare own-slot hits and cached keyed getters agree with the interpreter.
#[test]
fn aot_property_access_parity_ubsan() {
    let src = r##"
// One shape, several inline capacities, overflow slots, zero-capacity literals.
function grow(o) { o.a = 1; o.b = "s"; o.c = null; o.d = 2.5; return o; }
function Ctor() { grow(this); }
const read = o => "" + o.a + o.b + o.c + o.d;
function write(o, v) { o.a = v; o.d = v; return o; }
// Receivers whose own properties live in a side object of the same shape as an ordinary object.
const fn = grow(function () {}), arr = grow([1, 2]);
const getters = {};
Object.defineProperty(getters, "x", { get() { return this.y + 1; }, enumerable: true, configurable: true });
getters.y = 1;
Object.defineProperty(getters, "t", { get() { throw new Error("boom " + this.y); }, configurable: true });
Object.defineProperty(getters, "w", { set(v) {}, configurable: true });
const key = (o, k) => o[k];
function accessProp(k) { return this[k]; }
const bound = () => accessProp.call(getters, "x");
let out = "";
for (let i = 0; i < 60; i++) {
    const os = [grow({}), grow({ a: 0 }), grow({ a: 0, b: 0, c: 0, d: 0 }), new Ctor(), fn, arr, grow(Object.create({ z: 1 }))];
    for (const o of os) out = out.slice(-4000) + read(o) + read(write(o, i & 1 ? i : { toString() { return "o" + i; } }));
    getters.y = i;
    out += key(getters, "x") + ":" + bound() + key(getters, "w") + ("x" in getters) + Object.prototype.hasOwnProperty.call(getters, "t");
    try { key(getters, "t"); } catch (e) { out += e.message; }
    if (i === 30) Object.defineProperty(getters, "x", { value: 7, configurable: true, writable: true });
    if (i === 40) delete getters.x;
    if (i === 50) getters.__defineGetter__("x", () => "again");
}
print(out);
"##;
    super::in_op::check_parity("prop_access", src);
}
