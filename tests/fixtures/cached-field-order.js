globalThis.fieldRoot = { outer: { inner: { n: 1 } } };
function chain() { return fieldRoot.outer.inner.n; }
function unpack(o) {
  const { left, middle, right } = o;
  return [left && left.n, middle, right];
}
const o = { left: { n: 3 }, middle: null, right: 7 };
for (let i = 0; i < 8; i++) { chain(); unpack(o); }
let calls = 0;
Object.defineProperty(o, 'middle', { get() { calls++; this.right = 'changed'; return 2; } });
console.log(JSON.stringify(unpack(o)), calls);
function holder() {}
holder.inner = { n: 5 }; fieldRoot.outer = holder;
console.log(chain());
Object.defineProperty(holder, 'inner', { get() { calls++; return { n: 6 }; } });
console.log(chain(), calls);
fieldRoot.outer = Object.create({ inner: { n: 9 } });
console.log(chain());
try { unpack({ left: null, get middle() { throw 11; }, get right() { calls += 100; } }); }
catch (e) { console.log(e, calls); }
const proxy = new Proxy(o, { get(target, key) { calls++; return target[key]; } });
console.log(JSON.stringify(unpack(proxy)), calls);
