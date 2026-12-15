use super::{compile_js, extract_fn_body, find_fn_id, verify_aot_parity};

#[test]
fn aot_pic_proto_data_inline_and_overflow_soundness() {
    // Exercises inline PIC_PROTO_INLINE and PIC_PROTO_OVERFLOW reads in emit_pic_get_probe:
    // mixed own/inherited 2-way sites, field shadowing, aliased CSE invalidation on add,
    // live prototype value writes (SMI and boxed double), structural mutations (delete,
    // intermediate shadowing, setPrototypeOf on prototype and receiver, data->getter
    // redefinition), inherited getters, Object.create(null) chains, and nursery holder
    // survival/invalidation under GC on the same IC site.
    let src = r#"
"use strict";
const nullRoot = Object.create(null);
nullRoot.p0 = 10;
for (let i = 1; i < 20; i++) nullRoot["p" + i] = i * 10;

const mid = Object.create(nullRoot);
mid.tag = 7;

function Node(id) { this.id = id; }
Node.prototype = Object.create(mid);
Node.prototype.left = null;
Node.prototype.right = 2;

// Keep readHot returning individual field values (never summing undefined into NaN).
function readHot(o) {
  return String(o.left) + "," + String(o.right) + "," + String(o.tag) + "," + String(o.p0) + "," + String(o.p17);
}
function readNull(o) {
  return String(o.missing) + "," + String(o.p0);
}
function readGetter(o) {
  return o.acc;
}
// Aliased PutById add between two inherited GetById reads in one block (CSE invalidation).
function aliasedShadow(a, b) {
  const first = a.right;
  b.right = 77;
  return first + a.right;
}
function readNurseryInline(c) {
  return c.a + c.b;
}
function readNurseryOverflow(c) {
  return c.a + c.k15;
}

let accCalls = 0;
Object.defineProperty(Node.prototype, "acc", {
  get() { accCalls++; return this.id + 100; },
  configurable: true,
});

const out = [];
// Keep n1 on the original warmed shape (entries[0]) throughout prototype mutations;
// n2 covers 2-way own+proto (entries[1]); nShadow tests receiver shadowing separately.
const n1 = new Node(1);
const n2 = new Node(2);
n2.left = 50;
n2.p17 = 500;
const nShadow = new Node(3);
const bare = Object.create(null);

// Warm up inline + overflow prototype reads and 2-way own/proto mix.
let warmGetter = 0;
let lastHot1 = "", lastHot2 = "", lastNull = "";
for (let i = 0; i < 30; i++) {
  lastHot1 = readHot(n1);
  lastHot2 = readHot(n2);
  lastNull = readNull(bare) + "/" + readNull(n1);
  warmGetter += readGetter(n1);
}
out.push(lastHot1, lastHot2, lastNull, warmGetter, accCalls);

// Live value overwrite on prototype (inline + overflow, SMI + boxed double).
Node.prototype.right = 12.5;
nullRoot.p17 = 175.25;
out.push(readHot(n1), readHot(n2));

// Receiver shadowing on a separate instance (leaves n1's warmed shape intact).
nShadow.right = 99;
out.push(readHot(nShadow), readHot(n1));

// Aliased CSE add test: warm with distinct objects, then alias a === b.
for (let i = 0; i < 10; i++) {
  const x = new Node(10 + i);
  const y = new Node(100 + i);
  if (aliasedShadow(x, y) !== 25) throw new Error("unexpected unaliased result");
}
const aliasObj = new Node(999);
out.push(aliasedShadow(aliasObj, aliasObj), aliasObj.right);

// Intermediate prototype shadows grandparent overflow slot (bumps proto_epoch).
mid.p17 = 333;
out.push(readHot(n1), readHot(n2));

// Delete on intermediate prototype falls back to nullRoot.p17 (dict transition + epoch bump).
delete mid.p17;
out.push(readHot(n1));

// Delete on direct prototype (dict transition + SV_EMPTY, bumps proto_epoch).
delete Node.prototype.left;
out.push(readHot(n1), readHot(n2));

// Redefine cached prototype data field into an accessor getter (bumps proto_epoch).
let p0Calls = 0;
Object.defineProperty(nullRoot, "p0", {
  get() { p0Calls++; return 777; },
  configurable: true,
});
out.push(readHot(n1), p0Calls);

// Object.setPrototypeOf on an intermediate prototype (n1 shape unchanged, bumps proto_epoch)
// and then on n1 itself.
const altBase = Object.create(null);
altBase.p0 = 11;
for (let i = 1; i < 20; i++) altBase["p" + i] = i * 2;
Object.setPrototypeOf(mid, altBase);
out.push(readHot(n1), readHot(n2));

const alt = Object.create(null);
alt.p0 = 1; alt.p17 = 2; alt.tag = 3; alt.left = 4; alt.right = 5;
Object.setPrototypeOf(n1, alt);
out.push(readHot(n1));

// Reuse a single IC site on the same child before and after nursery-filling GC pressure.
// Allocate child first and attach a fresh literal prototype via setPrototypeOf so the holder
// remains in the nursery even under gc_stress; keep loop <= 2 iterations so both shapes sit
// in the 2-way inline entries[0..1].
let nurserySum = 0;
for (let i = 0; i < 2; i++) {
  const child = {};
  const np = { a: i + 3, b: i + 7 };
  Object.setPrototypeOf(child, np);
  nurserySum += readNurseryInline(child);
  const trash = [];
  for (let t = 0; t < 4096; t++) trash.push({ x: i + t, y: t * 2 });
  nurserySum += readNurseryInline(child) + (trash.length & 1);
}
for (let i = 0; i < 2; i++) {
  const np = { a: i, b: i + 1 };
  for (let j = 0; j < 18; j++) np["k" + j] = j + i;
  const child = Object.create(np);
  nurserySum += readNurseryOverflow(child);
  const trash = [];
  for (let t = 0; t < 4096; t++) trash.push({ x: i + t, y: t * 2 });
  nurserySum += readNurseryOverflow(child) + (trash.length & 1);
}
out.push(nurserySum);
console.log(out.join("|"));
"#;
    let ibc = compile_js(src);
    let c_src = verify_aot_parity("pic_proto_data", src, 19);
    // Verify generic-probe emission (not OOL/fast-leaf bypass) for the test functions.
    let read_hot_body = extract_fn_body(&c_src, find_fn_id(&ibc, "readHot"));
    assert!(
        read_hot_body.contains("PIC_PROTO_INLINE && (_ke >> 8)"),
        "expected readHot to compile with generic inline PIC_PROTO_INLINE probe"
    );
    assert!(
        read_hot_body.contains("PIC_PROTO_OVERFLOW && (_ke >> 8)"),
        "expected readHot to compile with generic inline PIC_PROTO_OVERFLOW probe"
    );
    let aliased_body = extract_fn_body(&c_src, find_fn_id(&ibc, "aliasedShadow"));
    assert!(
        aliased_body.contains("PIC_PROTO_INLINE && (_ke >> 8)")
            && aliased_body.contains("_cse_hdr_0")
            && aliased_body.contains("PIC_ADD_INLINE"),
        "expected aliasedShadow to emit generic PIC_PROTO_INLINE probe with CSE and PIC_ADD_INLINE"
    );
}
