function changes(left, right) {
  let count = 0;
  const a = Object.keys(left), b = Object.keys(right);
  for (let i = 0; i < b.length; i++) {
    const k = b[i];
    if (k !== "omit" && left[k] !== right[k]) count++;
  }
  for (let i = 0; i < a.length; i++) {
    const k = a[i];
    if (k !== "omit" && !(k in right)) count++;
  }
  return count;
}

function nested(left, right, count) {
  const a = Object.keys(left.before), b = Object.keys(right.after);
  for (let i = 0; i < b.length; i++) {
    const k = b[i];
    if (left.before[k] !== right.after[k]) count++;
  }
  for (let i = 0; i < a.length; i++) {
    const k = a[i];
    if (!(k in right.after)) count++;
  }
  return count;
}

const output = [], shared = {};
const left = { a: NaN, b: -0, c: "ab", d: shared, omit: 9 };
const right = { a: NaN, b: 0, c: ["a", "b"].join(""), d: shared, omit: 1 };
for (let i = 0; i < 8; i++) output.push(changes(left, right));
output.push(nested({ before: left }, { after: right }, 3));
output.push(nested({ before: left }, { after: right }, 9007199254740992));
output.push(changes({}, {}), changes({ a: 1, b: 0 }, { b: 1, a: 2 }));
output.push(changes({ v: BigInt("123") }, { v: BigInt("123") }));
output.push(changes({ v: BigInt("123") }, { v: BigInt("124") }));
const inherited = Object.create({ x: 1 });
output.push(changes({ x: 8 }, inherited));
const wide = {}, other = {};
for (let i = 0; i < 21; i++) { wide["v" + i] = i; other["v" + i] = 1; }
output.push(changes(wide, other));
const hidden = { a: 1 }, twin = { a: 1 }, sym = Symbol("key");
Object.defineProperty(hidden, "extra", { value: 1 });
hidden[sym] = 3;
output.push(changes(hidden, twin));
let reads = 0;
const getter = { get x() { reads++; return reads; } };
output.push(changes(getter, getter), reads);
const skipped = { get omit() { throw "excluded field"; }, x: 2 };
output.push(changes(skipped, skipped));
const second = { x: 2, y: 2 };
const first = { get x() { second.y = 3; return 2; }, y: 2 };
output.push(changes(first, second));
let traps = "";
const observed = new Proxy({ x: 1 }, {
  ownKeys(obj) { traps += "k"; return Object.keys(obj); },
  get(obj, key) { traps += "r"; return obj[key]; },
  has(obj, key) { traps += "h"; return key in obj; }
});
output.push(changes({ x: 1 }, observed), traps);
const dynamic = { get before() { reads++; return { x: reads }; } };
output.push(nested(dynamic, { after: { x: 0 } }, 2), reads);
try { changes(null, right); } catch (error) { output.push(error.name); }
if (!Object.isFrozen(Object)) {
  const original = Object.keys;
  let calls = 0;
  Object.keys = function (record) { calls++; return []; };
  output.push(changes({ a: 1 }, { a: 2 }), calls);
  Object.keys = original;
}
console.log(output.join("|"));
