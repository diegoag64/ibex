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

#[test]
fn ordered_copies_observe_aliases_and_stop_before_a_miss() {
    let src = r#"
        var Mode = {forward:1};
        function Link(a,b) { this.a=a; this.b=b; this.dir=1; }
        Link.prototype.source = function() { return this.dir == Mode.forward ? this.a : this.b; };
        Link.prototype.target = function() { return this.dir == Mode.forward ? this.b : this.a; };
        Link.prototype.move = function() { this.target().n = this.source().n; };
        function List() { this.rows=new Array(); }
        List.prototype.size = function() { return this.rows.length; };
        List.prototype.at = function(i) { return this.rows[i]; };
        List.prototype.run = function() {
            for (var i=0; i<this.size(); i++) {
                var row=this.at(i);
                row.move();
            }
        };
        function Cell(n) { this.n=n; }
        var a=new Cell(0), b=new Cell(1), c=new Cell(2), d=new Cell(3);
        var list=new List();
        list.rows.push(new Link(a,b),new Link(b,c),new Link(c,d));
        for (var k=0;k<12;k++) {
            a.n=k;
            list.run();
            print(b.n,c.n,d.n);
        }
        list.rows[1].a=new Cell(-11);
        list.run();
        print(b.n,c.n,d.n);
        list.rows[1].dir=0;
        c.n=42;
        list.run();
        print(list.rows[1].a.n,d.n);
        Mode.forward=0;
        list.run();
        print(a.n,b.n,c.n,d.n);
        Mode.forward=1;
        list.rows[1].dir=1;
        list.rows[1].a=new Cell(1.5);
        list.run();
        print(d.n);
        list.rows[1].a={get n(){ print("read",b.n); return 81; }};
        a.n=77;
        list.run();
        print(d.n);
        function replace(proto) { proto.source=function(){return new Cell(100);}; }
        replace(Link.prototype);
        list.run();
        print(d.n);
        "#;
    let compile = |source: &str| {
        ibex_compile::compile_source(
            source,
            &ibex_compile::CompileOptions {
                is_script: true,
                ..Default::default()
            },
        )
        .unwrap()
    };
    let ibc = compile(src);
    let code = ibex_aot::emit_c_module(&ibc).unwrap();
    assert!(code.contains("ordered SMI copies"));
    check_chunks(&ibc, "collection_methods", 1, false);
    for changed in [
        src.replace("this.target().n", "this.target().other"),
        src.replace("this.dir ==", "this.n =="),
        src.replace("return this.dir", "print(1); return this.dir"),
    ] {
        let code = ibex_aot::emit_c_module(&compile(&changed)).unwrap();
        assert!(!code.contains("ordered SMI copies"));
    }
}
