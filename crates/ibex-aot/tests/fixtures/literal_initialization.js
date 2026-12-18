function make(a, b, c) {
    return {a, b, c, constant: 17};
}

function join(a, b) {
    return a + b + "!";
}

const results = [];
const fresh = make("one", "two", 9);
results.push(Object.getPrototypeOf(fresh) === Object.prototype, fresh.toString(),
    Object.keys(fresh).join(","), fresh.constant);
fresh.extra = 41;
results.push(fresh.a, fresh.b, fresh.c, fresh.extra);
const ref = {};
const mixed = make(ref, undefined, -0);
results.push(mixed.a === ref, mixed.b === undefined, Object.is(mixed.c, -0), mixed.constant);
results.push(make(null, true, 2.25).c, join("a", "b"), join(2, 5), join("é", "ÿ"),
    join("雪", "\ud800").charCodeAt(1), join("", "").length, join("a".repeat(256), "b").length);
let effects = "";
const first = {valueOf() { effects += "a"; return 4; }};
const next = {valueOf() { effects += "b"; return 3; }};
results.push(join(first, next), effects);
try { join({valueOf() { throw 7; }}, next); } catch (error) { results.push(error, effects); }
console.log(results.join("|"));
