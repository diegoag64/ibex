function update(matrix, query, letter, previous, current, start, end, minimum) {
  for (let j = start; j < end; ++j) {
    const different = letter !== query[j];
    const replace = matrix[previous + j] + +different;
    const remove = matrix[previous + j + 1] + 1;
    const insert = matrix[current + j] + 1;
    const distance = matrix[current + j + 1] = Math.min(replace, remove, insert);
    if (distance < minimum) minimum = distance;
  }
  return minimum;
}

function observe(matrix, query, letter, previous, current, start, end, minimum) {
  const best = update(matrix, query, letter, previous, current, start, end, minimum);
  return best + "/" + matrix[current + 1] + "/" + matrix[current + end];
}

const results = [];
const bytes = new Uint8Array(12);
bytes.fill(255);
results.push(observe(bytes, "abcd", "z", 0, 6, 0, 4, Infinity));
const view = new Uint8Array(bytes.buffer, 2, 9);
results.push(observe(view, "éÿé", "ÿ", 1, 0, 0, 3, 7));
results.push(observe(view, "é水é", "水", 0, 4, 0, 3, 7));
results.push(observe(view, "a", "a", 0, 4, 0, 3, NaN));
results.push(observe([4, 3, 2, 1, 9, 9, 9], "aaa", "a", 0, 3, 0, 3, 9));
results.push(observe(bytes, "aaa", "a", 0, 3, 0.5, 2.5, -1));
const wide = new Uint8Array(604);
results.push(observe(wide, "x".repeat(300), "x", 0, 301, 0, 300, 9));
let calls = 0;
const values = [5, 4, 3, 2, 9, 9, 9];
Object.defineProperty(values, 0, { get() { ++calls; return 5; } });
results.push(observe(values, "aba", "a", 0, 3, 0, 3, 10), calls);

// Locked intrinsics reject replacement. The unlocked runner also tests a
// getter that changes its return value between iterations and then throws.
const builtin = Object.getOwnPropertyDescriptor(Math, "min");
if (builtin.configurable) {
  calls = 0;
  Object.defineProperty(Math, "min", { configurable: true, get() {
    if (++calls === 3) throw "stop";
    return calls === 1 ? builtin.value : function () { return 21; };
  } });
  try { update(wide, "abc", "z", 0, 301, 0, 3, 9); } catch (err) { results.push(err); }
  Object.defineProperty(Math, "min", builtin);
  results.push(calls, wide[302], wide[303], wide[304]);
}
console.log(results.join("|"));
