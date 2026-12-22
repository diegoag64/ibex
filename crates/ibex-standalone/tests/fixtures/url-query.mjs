// @ref LLP 0019.003#31-paths — the same query object in globals, modules and URLs.
import assert from "node:assert/strict";
import { URL, URLSearchParams as Params } from "node:url";
import { inspect } from "node:util";

assert.equal(Params, globalThis.URLSearchParams);
assert.equal(Params.prototype.entries, Params.prototype[Symbol.iterator]);
assert.equal(Params.prototype.get.length, 1);
assert.equal(Params.prototype.append.length, 2);
const url = new URL("https://example.org/??key=first&tag=red&tag=blue");
const p = url.searchParams;
assert(p instanceof Params);
assert.equal(p.get("?key"), "first");
assert.equal(String(new Params(p)), "%3Fkey=first&tag=red&tag=blue");

const cursor = p.entries();
assert.equal(cursor[Symbol.iterator](), cursor);
assert.equal(Object.getPrototypeOf(cursor), Object.getPrototypeOf(p.keys()));
assert.equal(Object.prototype.toString.call(cursor), "[object URLSearchParams Iterator]");
assert.deepEqual(cursor.next().value, ["?key", "first"]);
assert.equal(inspect(cursor), "URLSearchParams Iterator { [ 'tag', 'red' ], [ 'tag', 'blue' ] }");
assert.deepEqual(cursor.next().value, ["tag", "red"]);
url.search = " a=b&&emoji=🌍&z=end ";
assert.equal(p, url.searchParams);
assert.deepEqual(cursor.next(), { value:["z", "end "], done:false });
assert(cursor.next().done);
p.append("last", "+");
assert.deepEqual(cursor.next().value, ["last", "+"]);
assert.deepEqual(Array.from(p.keys()), [" a","emoji","z","last"]);
assert.match(inspect(url), /searchParams: URLSearchParams/);

function replace(name) {
  return { toString() {
    p.set("v", "new");
    p.append("v", "next");
    return name;
  } };
}
url.search = "";
assert.equal(p.get(replace("v")), "new");
url.search = "";
assert.deepEqual(p.getAll(replace("v")), ["new","next"]);
url.search = "";
assert(p.has("v", replace("next")));
url.search = "";
p.append("w", replace("tail"));
assert.equal(url.search, "?v=new&v=next&w=tail");
url.search = "";
p.set(replace("k"), undefined);
assert.equal(url.search, "?v=new&v=next&k=undefined");
url.search = "";
p.delete("v", replace("new"));
assert.equal(url.search, "?v=new&v=next");
url.search = "";
p.delete(replace("v"), "new");
assert.equal(url.search, "?v=next");

// Replacing the owner's entire list is distinct from editing the list.
const reset = { toString() { url.search = "v=~"; return "v"; } };
assert.equal(p.get(reset), "next");
assert.equal(p.get("v"), "~");
p.set(reset, "same");
assert.equal(url.search, "?v=same");
p.set(reset, "detached");
assert.equal(url.search, "?v=%7E");
p.delete(reset);
assert.equal(url.search, "?v=%7E");
p.append(reset, "actual");
assert.equal(url.search, "?v=%7E&v=actual");

let reads = 0;
const sequence = { get [Symbol.iterator]() {
  reads++;
  return function* () {
    yield new Set(["item", 1]);
    yield ["item", 2];
  };
} };
const copied = new Params(sequence);
assert.equal(reads, 2);
assert.equal(inspect(copied), "URLSearchParams { 'item' => '1', 'item' => '2' }");
assert.equal(String(new Params({ ["__proto__"]:1, x:[2,3] })), "__proto__=1&x=2%2C3");
assert.equal(String(new Params({ ["\ud800"]:1, ["\ud801"]:2 })), "%EF%BF%BD=2");
assert.throws(() => new Params({ [Symbol("s")]:0 }), TypeError);
assert.throws(() => new Params({ [Symbol.iterator]:1 }), {code:"ERR_ARG_NOT_ITERABLE"});
let closed = false;
function* invalid() {
  try { yield ["short"]; } finally { closed = true; }
}
assert.throws(() => new Params(invalid()), {code:"ERR_INVALID_TUPLE"});
assert(closed);
assert.throws(() => p.append("k"), {code:"ERR_MISSING_ARGS"});
assert.throws(() => p.get(), {code:"ERR_MISSING_ARGS"});
assert.throws(() => p.forEach(1), {code:"ERR_INVALID_ARG_TYPE"});
assert.throws(() => p.get.call({}, "v"), {code:"ERR_INVALID_THIS"});
assert.throws(() => cursor.next.call(p), {code:"ERR_INVALID_THIS"});
console.log("ok");
