let events = [];
function walk(next, weights, start, op) {
  let pos = start, sum = 0;
  do {
    const value = weights[pos];
    sum = sum + op(value, 2);
    pos = next[pos];
    if (pos === -1) return sum;
    if (pos === -2) {
      events.push(sum);
      break;
    }
  } while (pos !== start);
  return sum;
}

const cycle = new Int32Array([2, 0, 1]);
const weights = new Float64Array([1, -2, 3]);
const out = [walk(cycle, weights, 0, Math.pow)];
cycle[1] = -1;
out.push(walk(cycle, weights, 0, Math.pow));
cycle[1] = -2;
out.push(walk(cycle, weights, 0, Math.pow), events.join(","));
out.push(walk(cycle, new Float32Array([1]), 0, Math.pow));
const offset = new Int32Array(new Int32Array([9, 1, -1, 9]).buffer, 4, 2);
out.push(walk(offset, new Uint8ClampedArray([5, 6]), 0, Math.pow));
let calls = 0;
const xs = [3, 4];
Object.defineProperty(xs, 0, { get() { ++calls; return 2; } });
out.push(walk(offset, xs, 0, Math.pow), calls);
const varying = new Float64Array([10, 2]);
function replacement(value, exponent) {
  ++calls;
  varying[1] = 7;
  return value - exponent;
}
out.push(walk(offset, varying, 0, replacement), calls);
try {
  walk(offset, xs, 0, function (x) { if (x === 4) throw "changed"; return 1; });
} catch (e) { out.push(e, calls); }

const long = new Uint32Array(521), costs = new Float64Array(521);
for (let i = 0; i < long.length; ++i) { long[i] = (i + 1) % long.length; costs[i] = i % 3; }
out.push(walk(long, costs, 0, Math.pow));
// The prefix loads the initial index and score. A miss there must restart
// the prefix, while a miss after a paid turn must resume at the loop header.
function scored(next, weights, seed, start, op) {
  if (start === -1) return 7;
  let sum = op(weights[start], 2);
  let pos = seed[start];
  do {
    const x = weights[pos];
    sum = sum + op(x, 2);
    pos = next[pos];
    if (pos === -1) return sum;
  } while (pos !== start);
  return sum;
}
const seed = new Int32Array([2, 0, 1]);
cycle[1] = -1;
out.push(scored(cycle, weights, seed, 0, Math.pow));
out.push(scored(cycle, new Float64Array([3]), seed, 0, Math.pow));
out.push(scored(cycle, weights, seed, -1, Math.pow));
out.push(scored(cycle, weights, [1, 0, 2], 0, Math.pow));
out.push(walk(offset, new Int16Array([1, 2]), 0, Math.pow));
out.push(walk(offset, new Float64Array([-0, Infinity]), 0, Math.pow));
out.push(walk(offset, new Float64Array([2, NaN]), 0, Math.pow));
function mixed(next, weights, powers, i, op) {
  let sum = 0;
  do {
    sum = sum + op(weights[i], powers[i]);
    i = next[i];
    if (i === -1) return sum;
  } while (i !== 0);
  return sum;
}
out.push(mixed(offset, new Float64Array([3, 2]), new Float64Array([2, 3]), 0, Math.pow));
out.push(scored(cycle, new Float64Array(0), seed, 0, Math.pow));
const resizable = new ArrayBuffer(16, { maxByteLength: 32 });
const variable = new Float64Array(resizable);
variable[0] = 4;
variable[1] = 5;
out.push(walk(offset, variable, 0, Math.pow));
resizable.resize(8);
out.push(walk(offset, variable, 0, Math.pow));
resizable.transfer();
out.push(walk(offset, variable, 0, Math.pow));
const storage = typeof SharedArrayBuffer === "function" ? new SharedArrayBuffer(16) : new ArrayBuffer(16);
const shared = new Float64Array(storage);
shared[0] = 3;
shared[1] = 7;
out.push(walk(offset, shared, 0, Math.pow));
console.log(out.join("|"));
