function parse(s) { return Number(s); }
function format(x, digits) { return x.toFixed(digits); }
const inputs = ["0.00", "09.50", "999999.99", "-0", "2.5", "7.0x", "００.００", " 0x10 "];
const results = [];
for (const s of inputs) {
    const n = parse(s);
    results.push(Object.is(n, -0) ? "-0" : String(n));
}
for (const n of [-0, -0.001, 0.00499, 0.005, 0.015, 0.125, 1.005, 2.675,
                 9.994, 9.996, 99.9951, 999999.9951, 1000000, NaN, Infinity]) {
    results.push(format(n, 2));
}
let effects = 0;
results.push(parse({ valueOf() { effects++; return 3; } }));
results.push(format(3.75, { valueOf() { effects++; return 1; } }));
try { format(0, 101); } catch (e) { results.push(e.name); }
results.push(effects);
const proto = Number.prototype;
if (Object.isExtensible(proto)) {
    const orig = globalThis.Number;
    const desc = Object.getOwnPropertyDescriptor(proto, "toFixed");
    globalThis.Number = x => { effects++; return "overridden:" + x; };
    Object.defineProperty(proto, "toFixed", {configurable: true, get() {
        effects++;
        return function(d) { return "getter:" + d; };
    }});
    results.push(parse("1.25"), format(3.5, 2), effects);
    Object.defineProperty(proto, "toFixed", desc);
    globalThis.Number = orig;
}
console.log(results.join("|"));
