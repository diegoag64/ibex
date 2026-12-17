function countBytes(text) {
    let result = 0, pos = 0;
    const length = text.length;
    while (pos < length) {
        const unit = text.charCodeAt(pos++);
        if ((unit & 0xffffff80) === 0) { result++; continue; }
        result += unit > 255 ? 3 : 2;
    }
    return result;
}
function putBytes(text, dst, cursor) {
    let pos = 0;
    const length = text.length;
    while (pos < length) {
        const unit = text.charCodeAt(pos++);
        if ((unit & 0xffffff80) === 0) { dst[cursor++] = unit; continue; }
        dst[cursor++] = 128;
    }
    return cursor;
}
function liveTemp(text) {
    let pos = 0, result = 0, last;
    const length = text.length;
    while (pos < length) {
        last = text.charCodeAt(pos++);
        if ((last & 0xffffff80) === 0) { result++; continue; }
        result += 3;
    }
    return [result, last].join(',');
}
function skipAhead(text) {
    let pos = 0;
    const length = text.length;
    while (pos < length) {
        const unit = text.charCodeAt(pos++);
        if ((unit & 0xffffff80) === 0) { pos++; continue; }
        pos += 2;
    }
    return pos;
}
const rows = ['', 'A', 'abcdefg', '12345678', 'a²c', 'Āx', '🚲', 'abc'.repeat(101), 'a'.repeat(261) + 'é'];
const result = [];
for (const text of rows) {
    const bytes = new Uint8Array(text.length + 8);
    const sub = bytes.subarray(2);
    const cursor = putBytes(text, sub, 3);
    let sum = 0;
    for (let i=0; i<bytes.length; i++) sum += bytes[i];
    result.push([countBytes(text), cursor, sum, liveTemp(text)].join('/'));
}
const near = new Int8Array(5);
result.push(putBytes('ABCDE', near, 3), near.join(','));
const plain = [];
result.push(putBytes('ABC', plain, 1), plain.join(','));
const log = [];
result.push(putBytes('abcd', new Proxy({}, {set(o,k,v) { log.push(k+'='+v); return true; }}), 0), log.join(','));
let called = 0, got = 0;
const proto = {charCodeAt(i) { ++called; return i === 1 ? 300 : 7; }};
const wrapped = Object.create(proto);
wrapped.length = 4;
const changed = new Uint8Array(5);
result.push(countBytes(wrapped),putBytes(wrapped,changed,1),changed.join(','),called);
proto.charCodeAt = function(i) { return 66; };
result.push(putBytes(wrapped,changed,1),changed.join(','));
const strange = {length:4, get charCodeAt(){++got; return function(i){return i+64;};}};
result.push(countBytes(strange),putBytes(strange,changed,0),got,changed.join(','));
const resizable = new ArrayBuffer(8, {maxByteLength: 32});
const tail = new Uint8Array(resizable, 2);
resizable.resize(5);
result.push(putBytes('ABCDE', tail, 1), tail.join(','));
const detached = new Uint8Array(resizable, 0, 4);
resizable.transfer();
result.push(putBytes('abc', detached, 0), detached.length, skipAhead('abéXYZ'));
const descriptor = Object.getOwnPropertyDescriptor(String.prototype, 'charCodeAt');
let calls = 0;
let mutable = false;
try {
    Object.defineProperty(String.prototype, 'charCodeAt', {
        configurable: true,
        value(i) { ++calls; return i === 1 ? 300 : 7; }
    });
    mutable = true;
} catch (e) {
    if (!(e instanceof TypeError)) throw e;
}
if (mutable) {
    const overridden = new Uint8Array(4);
    result.push(countBytes('abcd'), putBytes('abcd', overridden, 0), overridden.join(','), calls);
    let reads = 0;
    Object.defineProperty(String.prototype, 'charCodeAt', {
        configurable: true,
        get() { ++reads; return descriptor.value; }
    });
    result.push(countBytes('abcd'), putBytes('abcd', overridden, 0), overridden.join(','), reads);
    Object.defineProperty(String.prototype, 'charCodeAt', descriptor);
    result.push(countBytes('abcd'), putBytes('abcd', overridden, 0));
}
console.log(result.join('|'));
