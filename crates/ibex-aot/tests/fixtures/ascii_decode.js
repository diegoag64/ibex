function readText(bytes, offset, length, flushAt) {
    const end = offset + length;
    const units = [];
    let result = "";
    while (offset < end) {
        const byte = bytes[offset++];
        if ((byte & 128) === 0) {
            units.push(byte);
        } else {
            units.push(63);
        }
        if (units.length >= flushAt) {
            result += String.fromCharCode(...units);
            units.length = 0;
        }
    }
    return result + String.fromCharCode(...units);
}
function spread(codes) {
    return String.fromCharCode(...codes);
}

const results = [];
const bytes = new Uint8Array([255, 65, 66, 67, 68, 69, 128]);
results.push(readText(bytes, 1, 6, 4));
results.push(readText(new Uint8ClampedArray(bytes), 0, 7, 3));
results.push(readText(new Int8Array([-1, 90]), 0, 2, 16));
results.push(readText([70, 71], 0, 2, 1));
const backing = new Uint8Array([0, 72, 73, 0]);
results.push(readText(backing.subarray(1, 3), 0, 2, 8));
results.push(spread(Array(20).fill(74)).length, spread([256, 65]).charCodeAt(0));
let conversions = 0;
results.push(spread([{valueOf() { conversions++; return 75; }}]), conversions);
if (!Object.isFrozen(Array.prototype)) {
    const original = Array.prototype.push;
    let count = 0, changed;
    try {
        Array.prototype.push = function(v) { count++; return original.call(this, v + 1); };
        changed = readText(bytes, 1, 3, 16);
    } finally { Array.prototype.push = original; }
    results.push(changed, count);
    const saved = String.fromCharCode;
    try { String.fromCharCode = () => "other"; changed = spread([76]); }
    finally { String.fromCharCode = saved; }
    results.push(changed);
}
print(results.join("|"));
