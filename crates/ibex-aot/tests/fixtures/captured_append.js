function makeSink() {
  let text = "";
  return {
    push(chunk) { if (chunk !== null) text += chunk; return true; },
    read() { return text; }
  };
}
function flush(sink, values) {
  let i = 0;
  for (; i < values.length - 1; i++) sink.push(values[i]);
  if (i < values.length) sink.push(values[i]);
}
const sink = makeSink(), values = ["a", "", "β", "d", "e", null];
flush(sink, values);
const alternate = makeSink();
flush(alternate, values);
let observed = "";
const mixed = ["x", { toString() { observed += sink.read(); return "y"; } }, "z"];
flush(sink, mixed);
const lookup = { get push() { observed += "!"; return sink.push; } };
flush(lookup, ["1", "2", "3"]);
const sparse = ["a", , "c"];
Object.defineProperty(sparse, "1", { get() { return sink.read().length; } });
flush(sink, sparse);
console.log(sink.read() + "|" + alternate.read() + "|" + observed);
