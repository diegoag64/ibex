use super::{check_chunks, compile_ts};

// A miss at other.a must not replay the swap. Both the frozen receiver
// and the inherited field make the earlier stores observable.
#[test]
fn property_loops_resume_after_writes() {
    let ibc = compile_ts(
        r#"
        "use strict";
        function swap(p, other) {
            while (p.next) {
                let v = p.a;
                p.a = p.b;
                p.b = v;
                other.a = p.a;
                p = p.next;
            }
            return p.a;
        }
        function listNode(next, a, b) { return {next, a, b}; }
        let end = listNode(null, 10, 11);
        let mid = listNode(end, 2, 3);
        let head = listNode(mid, 4, 5);
        for (let i=0; i<6; i++) print(swap(head, head), head.a, mid.b);
        let boxed = listNode(end, 0.125, 1.25);
        print(swap(boxed, boxed), boxed.a, boxed.b);
        try { swap(boxed, Object.freeze(listNode(null, 1, 2))); }
        catch (e) { print(e.name, boxed.a, boxed.b); }
        let proto = {a: 42};
        let other = Object.create(proto);
        print(swap(head, other), head.a, head.b, other.a, proto.a);
        delete mid.b;
        mid.extra = 42;
        mid.b = 7;
        print(swap(head, other), head.a, head.b, mid.a, mid.b);

        function descend(p, x) {
            while (p.key < x) {
                if (!p.right) break;
                let q = p.right;
                p.right = q.left;
                q.left = p;
                p = q;
            }
            return p;
        }
        function node(key, left, right) { return {key, left, right}; }
        for (let i=0; i<8; ++i) {
            let leaf = node(3, null, null);
            let pivot = node(4, leaf, null);
            let top = node(2, null, pivot);
            if (i===6) pivot.extra = 1;
            if (i===7) pivot.key = {valueOf() {print(top.right.key); return 5;}};
            let root = descend(top, i===1 ? 1 : 5);
            print(root===top, top.right===leaf, root.left===top);
        }

        function reverseRepeatedly(p) {
            for (let i=0; i<5; ++i) {
                let prev = null;
                while (p.next) {
                    let next = p.next;
                    p.next = prev;
                    prev = p;
                    p = next;
                }
                p.next = prev;
            }
            return p;
        }
        let chain = null;
        for (let i=0; i<24; ++i) chain = {next:chain, value:i};
        chain = reverseRepeatedly(chain);
        print(chain.value, chain.next.value);

        // A break can jump directly to a different loop's hoisted array load.
        function adjacent(first, arrays, n) {
            let s = 0;
            for (let k=0; k<n; ++k) {
                let ta = arrays[k], i = 0, p = first;
                while (p.next) {
                    if (p.stop) break;
                    p.a = p.b;
                    p.b = p.a;
                    p.a = p.b;
                    p = p.next;
                }
                do { s = s*10 + ta[i]; i = i + p.one; } while (i < 2);
            }
            return s;
        }
        function link(next, stop) { return {next, stop, a:1, b:2, one:1}; }
        let first = link(link(null, false), true);
        for (let i=0; i<6; ++i) first = link(first, false);
        let arrays = [new Uint8Array([1,1]), new Uint8Array([2,2]),
                      new Uint8Array([3,3]), new Uint8Array([4,4])];
        print(adjacent(first, arrays, 1), adjacent(first, arrays, 4));
        "#,
    );
    check_chunks(&ibc, "property_loop", 4, false);
}
