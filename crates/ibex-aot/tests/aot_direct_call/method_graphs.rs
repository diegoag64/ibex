use super::*;

fn compile_script(source: &str) -> Vec<u8> {
    compile_source(source, &CompileOptions { is_script: true, ..Default::default() }).unwrap()
}

/// Ordinary code, for a graph that is too large next to its own small script.
pub(super) fn graph_context(copies: usize) -> String {
    format!("function unused(o) {{ {} }}", "o.a = o.b + o.c; if (o.a > o.d) o.b = o.e;".repeat(copies))
}

fn unused() -> String {
    graph_context(40)
}

fn roots(source: &str) -> usize {
    ibex_aot::emit_c_module(&compile_script(source)).unwrap().matches("__attribute__((noinline)) int32_t ibex_aot_ty_root_").count()
}

/// Run `source` through the graph and through the same C without graph entries. Output and fuel
/// must agree, also when fuel runs out inside the graph. The graph must finish `hits` and leave
/// `exits` activations. The C as emitted, which waits for long loops, must agree too. Returns how
/// many activations entered the graph there.
fn check_graph(name: &str, source: &str, hits: usize, exits: usize) -> usize {
    let ibc = compile_script(source);
    check_graph_c(name, &ibc, ibex_aot::emit_c_module(&ibc).unwrap(), hits, exits)
}

/// `check_graph` for C that a test has edited.
fn check_graph_c(name: &str, ibc: &[u8], emitted: String, hits: usize, exits: usize) -> usize {
    let hot = "#define TY_HOT(fm) ((fm).init_data == 1u)";
    assert_eq!(emitted.matches(hot).count(), 1, "{name}");
    let count_tries = |c: &str| format!("#include <stdio.h>\n{c}")
        .replace("    if(!t.st){vm->", "    if(t.st<2u)fputs(t.st?\"exit\\n\":\"hit\\n\",stderr);\n    if(!t.st){vm->");
    // Every activation of a method with a graph tries it, so a difference cannot hide.
    let c = emitted.replace(hot, "#define TY_HOT(fm) 1");
    let ordinary = emitted.replace(hot, "#define TY_HOT(fm) 0");
    let dir = TempDir::new(name);
    let bins = [("graph", count_tries(&c)), ("ordinary", ordinary), ("emitted", count_tries(&emitted))].map(|(kind, c)| {
        let bin = dir.path().join(kind).with_extension(EXE_EXTENSION);
        let opts = CompileAotOptions { ubsan: true, ..Default::default() };
        ibex_aot::link_c_with_runtime(&c, ibex_aot::fnv1a64(ibc), &bin, &ensure_aot_rt_lib(), &opts).unwrap();
        bin
    });
    let run = |bin: &std::path::Path, flag: &str, fuel: u64, stress: &str| {
        let mut cmd = Command::new(bin);
        cmd.args(["--no-lockdown", "--print-fuel"]).env("IBEX_GC_STRESS", stress);
        if fuel > 0 {
            cmd.arg(flag).arg(fuel.to_string());
        }
        let result = cmd.output().unwrap();
        let err = String::from_utf8_lossy(&result.stderr).into_owned();
        assert!(!err.contains("runtime error"), "{name}: {err}");
        let count = |s| err.lines().filter(|l| *l == s).count();
        let rest: Vec<_> = err.lines().filter(|l| !["hit", "exit"].contains(l)).map(str::to_owned).collect();
        let seen = (result.status.code(), String::from_utf8_lossy(&result.stdout).into_owned(), rest);
        (seen, count("hit"), count("exit"))
    };
    let (seen, hit, exit) = run(&bins[0], "", 0, "0");
    assert_eq!(seen, run(&bins[1], "", 0, "0").0, "{name}");
    assert_eq!(seen.0, Some(0), "{name}: {seen:?}");
    assert_eq!((hit, exit), (hits, exits), "{name}");
    let (skipping, hit, exit) = run(&bins[2], "", 0, "0");
    assert_eq!(seen, skipping, "{name} as emitted");
    for flag in ["--step-fuel", "--fuel"] {
        for fuel in [1, 7, 53, 259, 268, 277, 291, 309, 339, 404, 435, 501, 997, 33000] {
            let ordinary = run(&bins[1], flag, fuel, "0").0;
            assert_eq!(run(&bins[0], flag, fuel, "0").0, ordinary, "{name} {flag} {fuel}");
            assert_eq!(run(&bins[2], flag, fuel, "0").0, ordinary, "{name} as emitted {flag} {fuel}");
        }
    }
    let (stressed, stressed_hit, stressed_exit) = run(&bins[0], "", 0, "1");
    assert_eq!(stressed, run(&bins[1], "", 0, "1").0, "{name} under GC stress");
    assert!(hits + exits == 0 || stressed_hit + stressed_exit > 0, "{name} never enters the graph under GC stress");
    hit + exit
}

// @ref LLP 0024#11-typed-tier-2026-12-12 — a nested exit must preserve the hit already recorded
#[test]
fn method_graph_preserves_effects_across_polymorphic_calls_and_pauses() {
    check_graph("graph_effects", r#"
        function A(v) { this.v = v; this.hits = 0; }
        A.prototype.step = function(x) { this.hits = this.hits + 1; return this.v + x; };
        function B(v) { this.v = v; this.hits = 0; }
        B.prototype.step = function(x) { this.hits = this.hits + 1; return this.v ^ x; };
        function Walk(a, b) { this.a = a; this.b = b; this.n = 0; }
        Walk.prototype.apply = function(t, x) { return t.step(x); };
        Walk.prototype.run = function(n) {
            var x = 0;
            while (this.n < n) {
                this.n = this.n + 1;
                x = this.apply(this.a, x);
                x = this.apply(this.b, x);
            }
            return x;
        };
        var w = new Walk(new A(2), new B(1));
        function report(n) { console.log(w.run(n), w.n, w.a.hits, w.b.hits); }
        report(100);
        w.a.v = 1.5;
        report(200);
        w.a.v = 2684354;
        report(400);
        w.a.v = 2;
        Object.setPrototypeOf(w.a, B.prototype);
        report(500);
        Object.setPrototypeOf(w.a, A.prototype);
        w.b.step = function() { if (w.n == 650) throw new Error("late"); return 50; };
        report(580);
        try { report(700); } catch (e) { console.log(e.message, w.n, w.a.hits); }
    "#, 2, 4);
}

// @ref LLP 0024#11-typed-tier-2026-12-12 — an argument copied before `this` replaces it
#[test]
fn method_graph_guards_an_argument_that_shares_a_register_with_this() {
    check_graph("graph_argument", r#"
        function A(v) { this.v = v; this.w = 7; }
        A.prototype.inc = function() { this.v = this.v + 1; };
        A.prototype.swap = function(a) { var x = a; a = this; var y = x.w; x.w = 9; a.inc(); return y; };
        A.prototype.run = function(p, n) { var y = 0; while (this.v < n) y = this.swap(p); return y; };
        var p = { w: 42, z: 1, q: 2 };
        console.log(new A(0).run(p, 100), p.w, p.z, p.q);
    "#, 0, 1);
}

// @ref LLP 0024#11-typed-tier-2026-12-12 — `put` writes to the prototype that supplies `step`
#[test]
fn method_graph_without_checks_reads_the_method_before_its_argument() {
    // Keep the checked graph inside its code budget with compact global declarations.
    let source = &(graph_context(6) + r#"
        function A() { this.x = 1; this.y = null; }
        A.prototype.f = function(v) { return v; };
        function B() { this.y = null; this.x = 2; }
        B.prototype.f = function(v) { return 2 * v; };
        function R(a, b) { this.i = 0; this.a = a; this.b = b; this.s = 0; }
        R.prototype.go = function(o) { return o.f(o.x); };
        R.prototype.run = function() {
            this.i = 0; this.s = 0;
            while (this.i < 300) {
                this.i = this.i + 1;
                if (this.i > 250) this.s = this.s + this.go(this.b); else this.s = this.s + this.go(this.a);
            }
            return this.s;
        };
        var r = new R(new A(), new B());
        for (var k = 0; k < 4; k++) {
            if (k == 3) Object.defineProperty(B.prototype, 'f', { get: function() { console.log("lookup"); throw 9; } });
            try { console.log(r.run()); } catch (e) { console.log(e, r.i); }
        }
    "#);
    assert!(ibex_aot::emit_c_module(&compile_script(source)).unwrap().contains(" TyRet tycr_"));
    check_graph("graph_certified", source, 3, 0);
}

#[test]
fn method_graph_without_checks_knows_every_class_of_an_array() {
    let source = r#"
        function A(v) { this.v = v; }
        A.prototype.a = function() { return this.v; };
        function B(v) { this.v = v; }
        B.prototype.b = function() { return this.v + 100; };
        function R(x, y) { this.x = x; this.y = y; this.i = 0; }
        R.prototype.run = function() {
            var s = 0;
            while (this.i < 300) { s = s + this.x[0].a(); s = s + this.y[0].b(); this.i = this.i + 1; }
            return s;
        };
        var a = [new A(3)], b = [new B(4)];
        for (var k = 0; k < 3; k++) console.log(new R(a, b).run());
        try { console.log(new R(a, a).run()); } catch (e) { console.log(e.name); }
    "#;
    assert!(ibex_aot::emit_c_module(&compile_script(source)).unwrap().contains(" TyRet tycr_"));
    check_graph("graph_shared_array", source, 3, 1);
}

#[test]
fn method_graph_tells_classes_apart_by_shape_and_not_by_capacity() {
    check_graph("graph_capacity", r#"
        function A(x) { this.x = x; }
        A.prototype.foo = function() { this.x = this.x + 1; return 1; };
        function B(x) { this.x = x; }
        B.prototype.foo = function() { this.x = this.x + 1; return 64; };
        function Run() { this.n = 0; }
        Run.prototype.go = function(o, p, m) {
            var r = 0;
            while (this.n < m) { this.n = this.n + 1; r = r + o.foo(); r = r + p.foo(); r = r + o.foo(); }
            return r;
        };
        // The first instances of a class have more room for fields than later ones.
        var early = new A(1), b = new B(1), late = null;
        for (var i = 0; i < 200; i++) { late = new A(i); b = new B(i); }
        function t(o, p) { var r = new Run(); console.log(r.go(o, p, 10), o.x, p.x); }
        t(early, b); t(b, early); t(early, late); t(late, early); t(b, late); t(early, b); t(late, b);
    "#, 7, 0);
}

#[test]
fn method_graph_notices_a_nested_constructor_that_moved() {
    check_graph("graph_nested", r#"
        function set(o, k, f) { o[k] = f; }
        function G() {}
        G.a = 0; G.b = 1; G.c = 2; G.d = 3; G.e = 4; G.f = 5; G.g = 6; G.h = 7; G.i = 8;
        G.j = 0; G.k = 1; G.l = 2; G.m = 3; G.n = 4; G.o = 5; G.p = 6; G.q = 7; G.r = 8;
        G.N = function(v) { this.v = v; };
        G.N.prototype.get = function() { return this.v; };
        function Other(v) { this.v = 7; }
        set(Other.prototype, 'get', function() { return 1000; });
        new Other(1).get();
        function R() { this.n = 0; this.last = null; }
        R.prototype.run = function(m) {
            var s = 0;
            while (this.n < m) { this.n = this.n + 1; var o = new G.N(this.n); this.last = o; s = s + o.get(); }
            return s;
        };
        function go() { var r = new R(); console.log(r.run(100), r.last.constructor === G.N); }
        go(); go();
        // Later entries trust addresses only once nothing moves any more.
        var keep; for (var i = 0; i < 150000; i++) keep = [keep && 1, i];
        go(); go();
        for (var i = 0; i < 40; i++) set(G, 'u' + i, i);
        set(G, 'N', Other);
        go(); go();
    "#, 3, 1);
}

/// `source`, which must get a copy without checks.
fn certified(source: &str) -> &str {
    assert!(ibex_aot::emit_c_module(&compile_script(source)).unwrap().contains(" TyRet tycr_"));
    source
}

#[test]
fn method_graph_without_checks_knows_every_object_it_can_reach() {
    // `cur` holds null or one of two classes, which no spec describes.
    check_graph("graph_untyped_field", certified(&(unused() + r#"
        function A(x) { this.x = x; this.hits = 0; }
        A.prototype.step = function() { this.hits = this.hits + 1; return this.x + 1; };
        function B(y) { this.y = y; }
        B.prototype.step = function() { return this.y + 1; };
        function R(a, b) { this.n = 0; this.s = 0; this.a = a; this.b = b; this.cur = null; }
        R.prototype.run = function() {
            while (this.n < 60) {
                this.n = this.n + 1;
                if (this.cur !== null) this.s = this.s + this.cur.step();
                if ((this.n & 1) == 0) this.cur = this.a; else this.cur = this.b;
            }
            return this.s;
        };
        function t(x) { var r = new R(new A(1), new B(1)); r.cur = new A(x); console.log(r.run()); }
        t(1); t(2); t(1.5); t(0.25); t(1);
    "#)), 3, 2);
}

#[test]
fn method_graph_without_checks_follows_types_to_the_end() {
    // The type of `x` is known only after eight rounds of the loop.
    check_graph("graph_long_loop_facts", &(unused() + r#"
        function R() { this.n = 0; this.x = 1; this.s = 0; }
        R.prototype.peek = function() { return this.x; };
        R.prototype.run = function() {
            var a = 1, b = 1, c = 1, d = 1, e = 1, f = 1, g = 1, h = 1;
            while (this.n < 60) {
                this.n = this.n + 1; this.x = a;
                a = b; b = c; c = d; d = e; e = f; f = g; g = h; h = true;
                this.s = this.s + this.peek();
            }
            return this.s;
        };
        for (var k = 0; k < 2; k++) { var r = new R(); console.log(r.run(), r.x); }
    "#), 0, 2);
    // Here it arrives through 25 returns.
    let chain: String = (0..24).map(|k| format!("R.prototype.g{k} = function() {{ return this.g{}(); }};\n", k + 1)).collect();
    check_graph("graph_long_call_facts", &format!(r#"{}
        function R() {{ this.n = 0; this.x = 1; this.s = 0; this.f = true; }}
        {chain}
        R.prototype.g24 = function() {{ return this.f; }};
        R.prototype.peek = function() {{ return this.x; }};
        R.prototype.run = function() {{
            while (this.n < 60) {{
                this.n = this.n + 1; this.x = 2;
                if (this.n == 30) this.x = this.g0();
                this.s = this.s + this.peek();
            }}
            return this.s;
        }};
        for (var k = 0; k < 2; k++) {{ var r = new R(); console.log(r.run(), r.x); }}
    "#, unused()), 0, 2);
}

#[test]
fn method_graph_compiles_calls_that_never_find_their_method() {
    check_graph("graph_wrong_class", &(unused() + r#"
        function A(v) { this.v = v; }
        A.prototype.only = function() { return this.v; };
        function B(w) { this.w = w; }
        B.prototype.other = function() { return this.w; };
        function pass(o) { return o.other(); }
        function loop(n) { var t = 0; while (n > 0) { n = n - 1; t = t + pass(new A(n)); } return t; }
        function R(x, y) { this.n = 0; this.s = 0; this.x = x; this.y = y; }
        R.prototype.run = function() {
            while (this.n < 30) {
                this.n = this.n + 1;
                this.s = this.s + this.x[0].only();
                if (this.n > 20) this.y = this.x;
                this.s = this.s + this.y[0].other();
            }
            return this.s;
        };
        console.log(loop(0));
        for (var k = 0; k < 2; k++) {
            try { console.log(loop(3)); } catch (e) { console.log(String(e)); }
            var r = new R([new A(1)], [new B(2)]);
            try { console.log(r.run()); } catch (e) { console.log(String(e), r.n, r.s); }
        }
    "#), 0, 3);
}

#[test]
fn method_graph_without_checks_sees_stores_through_another_name() {
    check_graph("graph_array_alias", &(unused() + r#"
        function R() { this.n = 0; this.arr = [,,,,]; this.arr[0] = 1; this.arr[1] = 2; this.q = null; this.d = true; this.s = 0; }
        R.prototype.put = function() { this.q[0] = this.d; return 0; };
        R.prototype.run = function() {
            while (this.n < 60) {
                this.n = this.n + 1;
                this.s = this.s + this.arr[this.n & 1];
                if (this.n == 30) { this.q = this.arr; this.put(); }
            }
            return this.s;
        };
        for (var i = 0; i < 3; i++) { var r = new R(); console.log(r.run(), r.arr[0]); }
    "#), 0, 3);
}

#[test]
fn method_graph_sees_an_own_method_of_an_object_that_grew() {
    check_graph("graph_own_method", &(unused() + r#"
        function A(v) { this.v = v; }
        A.prototype.grow = function(x) { this.late = x; return 1; };
        A.prototype.step = function() { return this.v; };
        function R() { this.n = 0; }
        R.prototype.run = function(a) {
            var s = 0;
            while (this.n < 60) { this.n = this.n + 1; s = s + a.grow(this.n); s = s + a.step(); }
            return s;
        };
        // No name in the script says that the second object has its own method.
        var a = new A(1), b = new A(2), key = ["st", "ep"].join("");
        a.late = 0; b.late = 0;
        b[key] = function() { return 100; };
        for (var k = 0; k < 3; k++) console.log(new R().run(a), new R().run(b), new R().run(new A(3)));
    "#), 6, 3);
}

#[test]
fn method_graph_exits_into_setters_and_length_getters() {
    check_graph("graph_resumable", &(unused() + r#"
        function A(v) { this.v = v; this.w = 0; }
        A.prototype.put = function(x) { this.w = x; return this.v; };
        function L(n) { this.length = n; }
        function R(a, b, o, at) { this.i = 0; this.s = 0; this.a = a; this.b = b; this.o = o; this.at = at; }
        R.prototype.inner = function(a, x) { this.s = this.s + a.put(x); return this.o.length; };
        R.prototype.step = function(a, x) { return this.inner(a, x) + 1; };
        R.prototype.run = function(n) {
            while (this.i < n) {
                this.i = this.i + 1;
                if (this.i >= this.at) this.s = this.s + this.step(this.b, this.i);
                else this.s = this.s + this.step(this.a, this.i);
            }
            return this.s;
        };
        function dive(n) { return n > 0 ? 1 + dive(n - 1) : 0; }
        var calls = 0, depth = 0, bad = 0;
        function own(o, key, value) {
            Object.defineProperty(o, key, {
                get: function() { calls++; if (depth) dive(depth); return value; },
                set: function(x) { calls++; if (depth) dive(depth); if (x === bad) throw new Error("no " + x); }
            });
            return o;
        }
        function go(b, o, at, n) {
            var r = new R(new A(1), b, o, at);
            try { console.log(r.run(n), r.i, calls); } catch (e) { console.log(String(e), r.i, r.s, calls); }
        }
        for (var k = 0; k < 4; k++) {
            go(own(new A(2), "w", 5), new L(3), 1 + 5 * k, 20);
            go(new A(2), own(new L(3), "length", 4), 9, 20);
        }
        bad = 12; go(own(new A(1), "w", 5), new L(1), 4, 30); bad = 0;
        for (depth = 246; depth < 256; depth++) go(own(new A(1), "w", 5), own(new L(2), "length", 4), 1, 3);
    "#), 0, 19);
}

#[test]
fn method_graph_tells_apart_classes_only_by_their_own_prototypes() {
    check_graph("graph_shared_prototype", &(unused() + r#"
        // Two constructors share one prototype object. B's method adds the field "y", which
        // hides A's method "y" on the same object.
        function A() { this.x = 1; }
        A.prototype.y = function() { return 1; };
        function B() { this.x = 2; }
        B.prototype = A.prototype;
        B.prototype.setY = function(v) { this.y = v; return 0; };
        function R(n) { this.i = 0; this.s = 0; this.n = n; }
        R.prototype.run = function(a, b, f) {
          while (this.i < this.n) {
            this.i = this.i + 1;
            this.s = this.s + a.y();   // 1 the first time
            b.setY(f);                 // b === a: a.y is now f
            this.s = this.s + a.y();   // 100
          }
          return this.s;
        };
        function g() { return 100; }
        var w = new A(); w.setY(g);                 // ordinary code makes the shape transition first
        // Long loops, so run() enters its graph from now on. A slice of fuel must end at the loop's own
        // backedge for that, hence the four phases.
        for (var p = 0; p < 4; p++) { new R(30000).run(new A(), new B(), g); g(); }
        for (var k = 0; k < 3; k++) { var a = new A(); var r = new R(5); console.log(r.run(a, a, g), r.i); }
    "#), 0, 0);
}

/// Found by review: a later closure took the nursery address of the one a witness had seen.
#[test]
fn method_graph_trusts_no_witness_that_a_minor_collection_can_reuse() {
    let source = unused() + r#"
        // The graph trusts a global function while the word in its global slot is unchanged.
        // A minor collection empties the nursery, so a later closure can get the same address.
        // From fill(400000) to the second loop of a round, every allocation is one 24-byte closure;
        // a 4 MiB nursery holds 174762 of them. Round 4 allocates exactly that many in between.
        function fill(c) { var t; while (c > 0) { t = function() {}; c = c - 1; } }
        var f0; function a0() { f0 = function(x) { return x + 1; }; } function b0() { f0 = function(x) { return x + 2; }; }
        function loop0(n) { var s = 0; while (n > 0) { n = n - 1; s = f0(s); } return s; }
        b0(); loop0(30000); f0(0); loop0(30000);   // long loops, so loop0() enters its graph from now on
        var f1; function a1() { f1 = function(x) { return x + 1; }; } function b1() { f1 = function(x) { return x + 2; }; }
        function loop1(n) { var s = 0; while (n > 0) { n = n - 1; s = f1(s); } return s; }
        b1(); loop1(30000); f1(0); loop1(30000);   // long loops, so loop1() enters its graph from now on
        var f2; function a2() { f2 = function(x) { return x + 1; }; } function b2() { f2 = function(x) { return x + 2; }; }
        function loop2(n) { var s = 0; while (n > 0) { n = n - 1; s = f2(s); } return s; }
        b2(); loop2(30000); f2(0); loop2(30000);   // long loops, so loop2() enters its graph from now on
        var f3; function a3() { f3 = function(x) { return x + 1; }; } function b3() { f3 = function(x) { return x + 2; }; }
        function loop3(n) { var s = 0; while (n > 0) { n = n - 1; s = f3(s); } return s; }
        b3(); loop3(30000); f3(0); loop3(30000);   // long loops, so loop3() enters its graph from now on
        var f4; function a4() { f4 = function(x) { return x + 1; }; } function b4() { f4 = function(x) { return x + 2; }; }
        function loop4(n) { var s = 0; while (n > 0) { n = n - 1; s = f4(s); } return s; }
        b4(); loop4(30000); f4(0); loop4(30000);   // long loops, so loop4() enters its graph from now on
        var f5; function a5() { f5 = function(x) { return x + 1; }; } function b5() { f5 = function(x) { return x + 2; }; }
        function loop5(n) { var s = 0; while (n > 0) { n = n - 1; s = f5(s); } return s; }
        b5(); loop5(30000); f5(0); loop5(30000);   // long loops, so loop5() enters its graph from now on
        var f6; function a6() { f6 = function(x) { return x + 1; }; } function b6() { f6 = function(x) { return x + 2; }; }
        function loop6(n) { var s = 0; while (n > 0) { n = n - 1; s = f6(s); } return s; }
        b6(); loop6(30000); f6(0); loop6(30000);   // long loops, so loop6() enters its graph from now on
        var f7; function a7() { f7 = function(x) { return x + 1; }; } function b7() { f7 = function(x) { return x + 2; }; }
        function loop7(n) { var s = 0; while (n > 0) { n = n - 1; s = f7(s); } return s; }
        b7(); loop7(30000); f7(0); loop7(30000);   // long loops, so loop7() enters its graph from now on
        var res = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        fill(400000); b0(); res[0] = loop0(200); fill(174757); a0(); res[1] = loop0(200);
        fill(400000); b1(); res[2] = loop1(200); fill(174758); a1(); res[3] = loop1(200);
        fill(400000); b2(); res[4] = loop2(200); fill(174759); a2(); res[5] = loop2(200);
        fill(400000); b3(); res[6] = loop3(200); fill(174760); a3(); res[7] = loop3(200);
        fill(400000); b4(); res[8] = loop4(200); fill(174761); a4(); res[9] = loop4(200);
        fill(400000); b5(); res[10] = loop5(200); fill(174762); a5(); res[11] = loop5(200);
        fill(400000); b6(); res[12] = loop6(200); fill(174763); a6(); res[13] = loop6(200);
        fill(400000); b7(); res[14] = loop7(200); fill(174764); a7(); res[15] = loop7(200);
        console.log(res.join(' '));
    "#;
    check_graph("graph_reused_address", &source, 24, 16);
    // The counts above depend on the sizes of the nursery and of a closure. Unless the graph also
    // checks what a witness holds, a later closure must still take an earlier one's address here.
    let ibc = compile_script(&source);
    let hot = ibex_aot::emit_c_module(&ibc).unwrap().replace("#define TY_HOT(fm) ((fm).init_data == 1u)", "#define TY_HOT(fm) 1");
    let held = "((t <= STAG_BOXED_DOUBLE || t == STAG_CELL) && (v & ~STAG_MASK) - vm->nursery_start < vm->nursery_size)";
    assert_eq!(hot.matches(held).count(), 1);
    let dir = TempDir::new("graph_reused_address_check");
    let output = |kind: &str, c: &str| {
        let bin = dir.path().join(kind).with_extension(EXE_EXTENSION);
        ibex_aot::link_c_with_runtime(c, ibex_aot::fnv1a64(&ibc), &bin, &ensure_aot_rt_lib(), &CompileAotOptions::default()).unwrap();
        Command::new(&bin).arg("--no-lockdown").output().unwrap().stdout
    };
    assert_ne!(output("checked", &hot), output("trusting", &hot.replace(held, "0")));
}

#[test]
fn method_graph_without_checks_leaves_typed_arrays_that_were_shared_shortened_or_frozen() {
    check_graph("graph_root_arrays", certified(&(unused() + r#"
        function A(v) { this.v = v; }
        A.prototype.get = function() { return this.v; };
        function R(arr, q) { this.n = 0; this.s = 0; this.arr = arr; this.q = q; }
        R.prototype.run = function() {
            while (this.n < 40) {
                this.n = this.n + 1;
                var a = this.arr[this.n & 1];
                if (a !== null) this.s = this.s + a.get();
                if (this.n == 20) this.q[1] = 7;
            }
            return this.s;
        };
        function mk() { var m = [, ,]; m[0] = new A(1); m[1] = new A(2); return m; }
        for (var k = 0; k < 3; k++) console.log(new R(mk(), [, ,]).run());
        var shared = mk(); try { console.log(new R(shared, shared).run()); } catch (e) { console.log(e.name); }
        var short = mk(); short.length = 1; try { console.log(new R(short, [, ,]).run()); } catch (e) { console.log(e.name); }
        var frozen = Object.freeze(mk()); try { console.log(new R(frozen, frozen).run()); } catch (e) { console.log(e.name); }
    "#)), 3, 3);
}

#[test]
fn method_graph_never_stores_to_a_prototype() {
    check_graph("graph_prototype", r#"
        function B() { this.step = null; }
        B.prototype.put = function(f) { this.step = f; };
        function E() { this.n = 0; }
        E.prototype.step = function() { return 1; };
        function D(c) { this.c = c; this.n = 0; }
        D.prototype.run = function(b, f) {
            var s = 0;
            while (this.n < 300) { this.n = this.n + 1; s = s + this.c.step(); if (this.n == 200) b.put(f); }
            return s;
        };
        // One own property, like an instance of B.
        var P = new B(); P.step = E.prototype.step; E.prototype = P;
        console.log(new D(new E()).run(P, function() { return 100; }), Object.keys(P).length);
    "#, 0, 1);
}

#[test]
fn method_graph_constructs_past_prototypes_that_intercept_a_field() {
    for (k, change) in [
        "Object.defineProperty(P.prototype, 'x', { set: function(v) { seen += v; }, get: function() { return 7; } });",
        "Object.defineProperty(Object.prototype, 'x', { set: function(v) { seen += v; }, get: function() { return 7; } });",
        "Object.defineProperty(P.prototype, 'x', { value: 7, writable: false });",
    ].into_iter().enumerate() {
        let source = format!(r#"
            var seen = 0;
            function P(x, y) {{ this.x = x; this.y = y; }}
            P.prototype.sum = function() {{ return this.x + this.y; }};
            function R() {{ this.i = 0; }}
            R.prototype.make = function(i) {{ return new P(i, 1); }};
            R.prototype.run = function(n) {{
                var s = 0;
                this.i = 0;
                while (this.i < n) {{ this.i = this.i + 1; s = s + this.make(this.i).sum(); }}
                return s;
            }};
            var r = new R();
            console.log(r.run(300), r.run(300));
            {change}
            try {{ console.log(r.run(300), r.run(300)); }} catch (e) {{ console.log(e.name); }}
            console.log(r.i, seen);
        "#);
        // The first run leaves the graph: no instance has the final shape yet.
        check_graph(&format!("graph_intercept{k}"), &source, 1, 1);
    }
}

// @ref LLP 0024#11-typed-tier-2026-12-12 — other cells keep a length where objects keep a shape
#[test]
fn method_graph_accepts_only_plain_objects() {
    check_graph("graph_kinds", r#"
        function T() {}
        T.prototype.step = function() { return 1; };
        function R() { this.i = 0; this.s = 0; }
        R.prototype.call = function(t) { return t.step(); };
        R.prototype.run = function(a, b) {
            this.i = 0; this.s = 0;
            while (this.i < 100) { this.i = this.i + 1; this.s = this.s + this.call(a); }
            this.s = this.s + this.call(b);
            return this.s;
        };
        var r = new R(), a = new T(), bad = 0;
        // One of these lengths is the shape of `a`.
        for (var len = 0; len < 2000; len++) {
            var b = new ArrayBuffer(len);
            Object.setPrototypeOf(b, T.prototype);
            b.step = function() { return 100; };
            if (r.run(a, b) !== 200) bad++;
        }
        console.log(bad);
    "#, 0, 2000);
}

// @ref LLP 0024#11-typed-tier-2026-12-12 — old-to-young stores need the barrier, holes stay holes
#[test]
fn method_graph_stores_young_objects_into_old_fields_and_arrays() {
    check_graph("graph_barrier", r#"
        function Node(v) { this.v = v; this.next = null; }
        Node.prototype.link = function(n) { this.next = n; return this.v; };
        function Target() { this.slots = [,,,,]; this.head = new Node(0); }
        Target.prototype.put = function(k, n) { this.slots[k] = n; return this.head.link(n); };
        function List() { this.early = new Target(); this.late = new Target(); this.i = 0; }
        List.prototype.run = function(pool, n) {
            var s = 0;
            this.i = 0;
            while (this.i < n) {
                var t = this.early;
                // Only the graph stores here, so no earlier store has recorded the target.
                if (this.i > 95) t = this.late;
                s = s + t.put(this.i & 3, pool[this.i & 7]);
                this.i = this.i + 1;
            }
            return s;
        };
        var list = new List(), junk = 0, ok = 0;
        function churn(n) { for (var i = 0; i < n; i++) junk = [junk && 1, i]; }
        churn(300000);
        for (var round = 0; round < 6; round++) {
            var pool = [];
            for (var i = 0; i < 8; i++) pool.push(new Node(round * 8 + i));
            list.run(pool, 104);
            pool = null;
            churn(300000);
            var t = list.late;
            if (t.head.next.v === round * 8 + 7 && t.slots[0].v === round * 8 + 4) ok++;
        }
        console.log(ok, list.late.slots.length);
    "#, 6, 0);
}

// @ref LLP 0024#11-typed-tier-2026-12-12 — frames that leave the graph charge like ordinary AOT
#[test]
fn method_graph_exits_charge_proxy_and_accessor_traps_like_ordinary_code() {
    check_graph("graph_traps", r#"
        function Cell(v) { this.v = v; }
        Cell.prototype.get = function() { return this.v; };
        function R(c) { this.c = c; this.o = c; this.i = 0; }
        // The swap comes after the loop has moved to the graph.
        R.prototype.step = function() { if (this.i == 150) this.c = this.o; return this.c.v; };
        R.prototype.run = function(n) {
            var s = 0;
            while (this.i < n) { this.i = this.i + 1; s = s + this.step(); }
            return s;
        };
        var cell = new Cell(1), r = new R(cell);
        console.log(r.run(200));
        var trapped = 0, proxy = new Proxy(new Cell(2), { get: function(t, k) { trapped++; return t[k]; } });
        var accessor = { get v() { trapped++; return 3; } };
        for (var k = 0; k < 8; k++) {
            r.i = 0;
            r.c = cell;
            r.o = k & 1 ? proxy : accessor;
            console.log(r.run(200), trapped);
        }
    "#, 1, 8);
}

// @ref LLP 0024#11-typed-tier-2026-12-12 — a resumed frame keeps the stack limit of ordinary AOT
#[test]
fn method_graph_exits_keep_the_recursion_limit() {
    check_graph("graph_depth", r#"
        function Cell(v) { this.v = v; }
        Cell.prototype.set = function(x) { this.v = x; };
        function Runner(c) { this.c = c; this.i = 0; }
        Runner.prototype.apply = function(x) { this.c.set(x); };
        Runner.prototype.step = function(x) { this.apply(x); };
        Runner.prototype.run = function(n) { while (this.i < n) { this.i = this.i + 1; this.step(this.i); } };
        function dive(n) { return n > 0 ? 1 + dive(n - 1) : 0; }
        var r = new Runner(new Cell(0)), depth, at;
        r.c.set = function(x) { this.v = x == at ? dive(depth) : x; };
        // The graph leaves at the first call, so a resumed frame makes it.
        for (at = 1; at < 4; at++) {
            for (depth = 245; depth < 257; depth++) {
                r.i = 0;
                try { r.run(80); } catch (e) { console.log(at, depth); }
            }
        }
    "#, 0, 36);
}

// @ref LLP 0024#11-typed-tier-2026-12-12 — the graph and its exits sit in shard_typed.c only
#[test]
fn method_graph_links_in_a_sharded_build() {
    let mut source = String::from(r#"
        function Cell(v) { this.v = v; }
        Cell.prototype.add = function(x) { this.v = this.v + x; return this.v; };
        function R(c) { this.c = c; this.i = 0; }
        R.prototype.step = function(d) { return this.c.add(d); };
        R.prototype.run = function(n, d) { while (this.i < n) { this.i = this.i + 1; this.step(d); } return this.c.v; };
        console.log(new R(new Cell(0)).run(300, 1), new R(new Cell(0.5)).run(300, 1));
    "#);
    for n in 0..100 {
        source.push_str(&format!("function other{n}(o) {{ o.x = o.y + {n}; return o.x; }}\n"));
    }
    let ibc = compile_source(&source, &CompileOptions { is_script: true, ..Default::default() }).unwrap();
    assert!(ibex_aot::emit_c_module(&ibc).unwrap().contains("_ty_root_"));
    check_chunks(&ibc, "graph_shards", 0, false);
}

// @ref LLP 0024#11-typed-tier-2026-12-12 — bound functions show which call path a copy took
#[test]
fn method_graph_exits_take_the_call_path_of_ordinary_code() {
    let source = |padding: &str| format!(r#"
        function T() {{ this.x = 0; }}
        T.prototype.h = function() {{ this.x = this.x + 1; }};
        function R(t) {{ this.t = t; this.i = 0; }}
        R.prototype.f = function() {{ this.t.h(); }};
        R.prototype.run = function(n, b) {{
            while (this.i < n) {{ this.i = this.i + 1; this.f(); if (b) {{ {padding} }} }}
        }};
        var t = new T();
        t.h = t.h.bind(t);
        new R(t).run(200, 0);
        console.log(t.x);
    "#);
    check_graph("graph_bound", &source(""), 0, 1);
    // Enough branches that a few more labels would select the compact path.
    check_graph("graph_bound_wide", &(source(&"if (this.i < 5) this.i = this.i + 1;".repeat(9)) + &unused()), 0, 1);
    // Other callees of the copy, with few calls in the method and with enough for the compact path.
    for (name, callee) in [
        ("native", "Math.abs"),
        ("bound", "t.h.bind(t)"),
        ("call", "t.h.call.bind(t.h, t)"),
        ("proxy", "new Proxy(t.h, { apply: function(f, o, a) { t.x = t.x + 2; return f.apply(t, a); } })"),
        ("closure", "function(a) { t.x = t.x + a; if (a > 190) throw new Error('late'); }"),
    ] {
        for calls in [1, 12] {
            check_graph(&format!("graph_{name}_{calls}"), &format!(r#"
                function T() {{ this.x = 0; }}
                T.prototype.h = function(a) {{ this.x = this.x + a; }};
                function R(t) {{ this.t = t; this.i = 0; }}
                R.prototype.f = function() {{ var t = this.t[this.i >> 7]; {} }};
                R.prototype.run = function(n) {{ while (this.i < n) {{ this.i = this.i + 1; this.f(); }} }};
                var t = new T(), other = new T(), r = new R([t, other]);
                other.h = {callee};
                try {{ r.run(200); }} catch (e) {{ console.log(e.message); }}
                console.log(t.x, other.x, r.i);
            "#, "t.h(this.i);".repeat(calls)), 0, 1);
        }
    }
}

// @ref LLP 0024#11-typed-tier-2026-12-12 — a native callee after an exit can pause and read positions
#[test]
fn method_graph_exits_publish_the_position_of_a_native_call() {
    check_graph("graph_paid", r#"
        function R() { this.i = 0; }
        R.prototype.inc = function() { this.i = this.i + 1; };
        R.prototype.run = function(a) {
            while (this.i < 500) {
                this.inc();
                if (this.i == 400) {
                    a.fill(this.i);
                    throw this.i;
                }
            }
        };
        var a = new Array(400000);
        try { new R().run(a); } catch (e) { console.log(e, a[399999]); }
    "#, 0, 1);
    check_graph("graph_position", r#"
        function R() { this.i = 0; }
        R.prototype.inc = function() { this.i = this.i + 1; };
        R.prototype.run = function(E) {
            while (this.i < 500) {
                this.inc();
                if (this.i == 155) {
                    var message = "bad";
                    throw E(message);
                }
            }
        };
        for (var j = 0; j < 5; j++) try { new R().run(Error); } catch (e) { console.log(e.stack); }
    "#, 0, 5);
}

// @ref LLP 0024#11-typed-tier-2026-12-12 — only methods that do long loops try the graph
#[test]
fn method_graph_waits_for_long_loops() {
    let source = |calls: &str| format!(r#"
        function C(v) {{ this.v = v; }}
        C.prototype.inc = function() {{ this.v = this.v + 1; }};
        C.prototype.run = function(n) {{ while (this.v < n) this.inc(); return this.v; }};
        var s = 0;
        {calls}
        console.log(s);
    "#);
    let long = "for (var i = 0; i < 200; i++) s += new C(0).run(2000);";
    let short = "for (var i = 0; i < 60000; i++) s += new C(0).run(3);";
    let paid = "for (var i = 0; i < 30000; i++) s += new C(0).run(40);";
    // Fill the nursery, so that a minor collection moves the global object out of it.
    let promote = "for (var i = 0; i < 400000; i++) new C(i);";
    // A function that calls itself, with about a hundred witnesses for calls it never makes.
    let classes: String = (0..12).map(|c| format!("function K{c}() {{ this.k{c} = 1; }} K{c}.prototype.m{c} = function() {{ return 1; }};\n")).collect();
    let rare: String = (0..12).map(|c| format!("new K{c}().m{c}();")).collect();
    let wide = format!("{classes} function g(o, n) {{ while (n > 0) {{ if (n > 100) return g(o, n - 100); n = n - 1; o.inc(); if (o.v < 0) {{ {rare} }} }} return o.v; }} {}", unused());
    // The graph cannot hold 0.5, so it leaves at the first store.
    let misses = "for (var i = 0; i < 200; i++) s += new C(0.5).run(2000);";
    for (name, calls, entered) in [
        ("graph_long", long.to_owned(), 150..200),
        ("graph_short", short.to_owned(), 1..40),
        ("graph_misses", misses.to_owned(), 1..12),
        // Short runs that pay for themselves, and ones that long runs pay for.
        ("graph_short_paid", format!("{promote}{paid}"), 15000..30000),
        ("graph_short_later", format!("{long}{short}"), 300..2000),
        // While a witness lives in the nursery, and when two VMs take turns, each entry checks everything again.
        ("graph_short_nursery", paid.replace("40", "20"), 1..100),
        ("graph_short_vms", format!("{promote}{}", paid.replace("40", "20")), 1..100),
        // A function that calls itself samples its calls, which can be much shorter than a slice.
        ("graph_short_calls", "function f(o, n) { while (n > 0) { if (n > 100) return f(o, n - 100); n = n - 1; o.inc(); } return o.v; }
            var c = new C(0); for (var i = 0; i < 60000; i++) s += f(c, 1);".to_owned(), 1..800),
        // Each of its tries checks all witnesses again, as long as the global object is in the nursery.
        ("graph_short_calls_wide", format!("{wide} var c = new C(0); for (var i = 0; i < 60000; i++) s += g(c, 1);"), 1..45),
        ("graph_mixed", "for (var i = 0; i < 200; i++) s += new C(0).run(2000) + new C(0).run(1) + new C(0).run(1);".to_owned(), 450..600),
        ("graph_long_later", format!("{short}{misses}{long}{long}{long}"), 400..650),
    ] {
        let ibc = compile_script(&source(&calls));
        let c = ibex_aot::emit_c_module(&ibc).unwrap();
        let call = "    TyRet t=ty_";
        assert_eq!(c.matches(call).count(), if name == "graph_short_calls_wide" { 2 } else { 1 }, "{name}");
        let c = format!("#include <stdio.h>\n{}", c.replace(call, &format!("    fputs(\"try\\n\", stderr);\n{call}")));
        let allowed = "uint32_t serial = ibex_aot_ty_allowed(vm, TY_ARGS);";
        assert_eq!(c.matches(allowed).count(), 1);
        let c = if name == "graph_short_vms" { c.replace(allowed, &format!("{allowed} static uint32_t turn; serial += turn++ & 1u;")) } else { c };
        let dir = TempDir::new(name);
        let bin = dir.path().join("wait").with_extension(EXE_EXTENSION);
        ibex_aot::link_c_with_runtime(&c, 0, &bin, &ensure_aot_rt_lib(), &CompileAotOptions::default()).unwrap();
        let result = Command::new(bin).arg("--no-lockdown").env("IBEX_GC_STRESS", "0").output().unwrap();
        assert!(result.status.success(), "{name}");
        let tries = String::from_utf8_lossy(&result.stderr).lines().filter(|l| *l == "try").count();
        assert!(entered.contains(&tries), "{name}: {tries}");
    }
}

fn has_graph(source: &str) -> bool {
    roots(source) > 0
}

// @ref LLP 0024#11-typed-tier-2026-12-12 — the graph has no counterpart to these loops
#[test]
fn method_graph_leaves_specialized_loops_to_ordinary_code() {
    let source = |inner: &str| format!(r#"
        function Acc() {{ this.v = 1; }}
        Acc.prototype.add = function(x) {{ this.v = this.v ^ x; }};
        function R() {{ this.acc = new Acc(); }}
        R.prototype.run = function(a, m, n) {{
            var s = 0;
            for (var j = 0; j < n; j = j + 1) {{ this.acc.add(j); {inner} }}
            return s;
        }};
        console.log(new R().run([1, 2, 3], 3, 2));
    "#);
    assert!(has_graph(&source("s = s + 1;")));
    assert!(!has_graph(&source("s = 0; for (var i = 0; i < m; i = i + 1) s = s + a[i];")));
}

// @ref LLP 0024#11-typed-tier-2026-12-12 — a callback alone does not bring functions into the graph
#[test]
fn method_graph_needs_more_than_an_indirect_call() {
    let source = |more: &str| format!(r#"
        function R() {{ this.i = 0; this.v = 0; }}
        R.prototype.add = function(x) {{ this.v = this.v + x; }};
        R.prototype.run = function(n, f) {{ while (this.i < n) {{ this.i = this.i + 1; f(this.i); {more} }} return this.v; }};
        function seen(x) {{ return x; }}
        console.log(new R().run(300, seen));
    "#) + &unused();
    assert!(!has_graph(&source("")));
    let c = ibex_aot::emit_c_module(&compile_script(&source("this.add(1);"))).unwrap();
    // `add`, `run` and `seen` are functions 2, 3 and 4.
    assert_eq!([2, 3, 4].map(|f| c.contains(&format!("TyRet ty_{f}("))), [true, true, false]);
}

// @ref LLP 0024#11-typed-tier-2026-12-12 — a check chain stops at four classes
#[test]
fn method_graph_declines_a_call_with_five_receiver_classes() {
    let source = |classes: usize| {
        let mut s = String::from(
            "function R(t) { this.t = t; this.i = 0; }
             R.prototype.run = function(n) { while (this.i < n) { this.i = this.i + 1; this.t.step(); } };\n",
        );
        for c in 0..classes {
            s += &format!("function C{c}() {{ this.v = 0; }} C{c}.prototype.step = function() {{ this.v = this.v + {c}; }}; new R(new C{c}()).run(9);\n");
        }
        s
    };
    assert!(has_graph(&source(4)));
    assert!(!has_graph(&source(5)));
}

// @ref LLP 0024#11-typed-tier-2026-12-12 — a read is stale once a call or an alias stores the field
#[test]
fn method_graph_rereads_a_field_after_a_call_or_an_aliased_store() {
    check_graph("graph_reread", r#"
        function Cell(v) { this.v = v; }
        Cell.prototype.add = function(x) { this.v = this.v + x; return 0; };
        Cell.prototype.call = function(o) { var a = this.v; o.add(1); return this.v + a; };
        Cell.prototype.store = function(o) { var a = this.v; o.v = a + 1; return this.v + a; };
        Cell.prototype.run = function(o, n) {
            var s = 0, i = 0;
            while (i < n) { i = i + 1; s = s + this.call(o) + this.store(o); }
            return s;
        };
        var c = new Cell(0);
        console.log(c.run(c, 200), c.v, c.run(new Cell(0), 200), c.v);
    "#, 2, 0);
}

// @ref LLP 0024#11-typed-tier-2026-12-12 — a method may be loaded for a class the call cannot reach
#[test]
fn method_graph_checks_each_method_it_loads() {
    // Only A has the field in the argument, so the call can only reach A's method.
    let source = |define: &str, call: &str| format!(r#"
        function A() {{ this.x = 1; }}
        A.prototype.f = function(v) {{ return 1; }};
        function B() {{ this.y = 2; }}
        B.prototype.f = function(v) {{ return 2; }};
        function R() {{ this.i = 0; }}
        R.prototype.go = function(o) {{ return {call}; }};
        R.prototype.run = function(a, b) {{
            var s = 0;
            while (this.i < 300) {{
                this.i = this.i + 1;
                if (this.i > 250) s = s + this.go(b); else s = s + this.go(a);
            }}
            return s;
        }};
        {define}
        try {{ console.log(new R().run(new A(), new B())); }} catch (e) {{ console.log(e); }}
    "#);
    let accessors = r#"
        Object.defineProperty(B.prototype, "x", { get: function() { console.log("x"); throw 7; } });
        Object.defineProperty(B.prototype, "f", { get: function() { console.log("f"); throw 9; } });
    "#;
    check_graph("graph_loaded", &source("", "o.f(o.x)"), 0, 1);
    check_graph("graph_loaded_two", &source("", "o.f(1, o.x)"), 0, 1);
    // The method of one class is an accessor, so no entry passes its checks.
    check_graph("graph_loaded_accessors", &source(accessors, "o.f(o.x)"), 0, 0);
    check_graph("graph_loaded_replaced", &source("B.prototype.f = function() { return 5; };", "o.f(o.x)"), 0, 1);
}

// @ref LLP 0024#11-typed-tier-2026-12-12 — only a path that always throws may leave the graph
#[test]
fn method_graph_needs_a_normal_path_through_each_method() {
    let source = |body: &str| format!(r#"
        function C(v) {{ this.v = v; }}
        C.prototype.add = function(x) {{ {body} this.v = this.v + x; return this.v; }};
        function R(c) {{ this.c = c; this.i = 0; }}
        R.prototype.run = function(n) {{ while (this.i < n) {{ this.i = this.i + 1; this.c.add(1); }} return this.c.v; }};
        console.log(new R(new C(0)).run(300));
    "#);
    // `%` has no form in the graph.
    assert!(!has_graph(&source("if (x !== this.v) { if (x % 7 === 9999) throw 1; }")));
    assert!(!has_graph(&source("var y = x % 7; if (y == 9999) throw 1;")));
    let guarded = source("if (x == 9999) { if (x % 2 == 1) throw 1; throw x % 3; }");
    assert!(has_graph(&guarded));
    check_graph("graph_throw", &guarded, 1, 0);
}

// @ref LLP 0024#11-typed-tier-2026-12-12 — copies of ordinary code get a fixed share of the module
#[test]
fn method_graph_stays_small_next_to_its_module() {
    // Loops with a few calls or many, which can reach one class or four.
    let calls = |count: usize, classes: usize| {
        let mut source = String::from("function R(o) { this.o = o; this.i = 0; }\n");
        source += &format!(
            "R.prototype.run = function(n) {{ while (this.i < n) {{ this.i = this.i + 1; {} }} }};\n",
            "this.o.s(1);".repeat(count)
        );
        for c in 0..4 {
            source += &format!(
                "function C{c}() {{ this.v = 0; this.c{c} = 1; }} C{c}.prototype.s = function(x) {{ this.v = x; }};
                 new R(new C{}()).run(1);\n",
                c % classes
            );
        }
        source
    };
    assert_eq!(roots(&calls(4, 1)), 1);
    assert_eq!(roots(&calls(8, 4)), 0);
    assert_eq!(roots(&calls(12, 1)), 0);
    assert_eq!(roots(&(calls(12, 4) + &unused())), 1);
    // Many small methods, each with a loop.
    let mut many = String::from(
        "function Z() { this.v = 1; } Z.prototype.g = function(x) { this.v = x; return x; };
         function R(o) { this.o = o; this.i = 0; }\n",
    );
    for m in 0..40 {
        many += &format!(
            "R.prototype.r{m} = function(n) {{ while (this.i < n) {{ this.i = this.i + 1; this.o.g(1); {} }} }};\n",
            if m > 0 { format!("this.r{}(1);", m - 1) } else { String::new() }
        );
    }
    many += "new R(new Z()).r39(1);";
    assert!((5..35).contains(&roots(&many)), "{}", roots(&many));
}

// @ref LLP 0024#11-typed-tier-2026-12-12 — results do not show whether a loop tries or skips the graph
#[test]
fn method_graph_results_do_not_depend_on_earlier_tries() {
    let source = |history: &str| format!(r#"
        function Cell(v) {{ this.v = v; }}
        Cell.prototype.add = function(x) {{ this.v = this.v + x; }};
        function R(c) {{ this.c = c; this.i = 0; }}
        R.prototype.step = function(x) {{ this.c.add(x); }};
        R.prototype.run = function(n) {{ while (this.i < n) {{ this.i = this.i + 1; this.step(1); }} return this.c.v; }};
        function dive(n) {{ return n > 0 ? 1 + dive(n - 1) : 0; }}
        var ticks = 0;
        function tick() {{ ticks = ticks + 1; }}
        function pad(n) {{ for (var i = 0; i < n; i++) tick(); }}
        var trace = "", at = 0, depth = 0, r = new R(null);
        var plain = new Cell(0), bound = new Cell(0), deep = new Cell(0), fails = new Cell(0), reads = new Cell(0);
        bound.add = bound.add.bind(bound);
        deep.add = function(x) {{ this.v = this.v + x; if (r.i == at) dive(depth); }};
        fails.add = function(x) {{ this.v = this.v + x; if (r.i == at) throw new Error("add"); }};
        Object.defineProperty(reads, "add", {{ get: function() {{
            if (r.i == at) trace += "get" + r.c.v;
            return function(x) {{ if (r.i == at) trace += "call"; this.v = this.v + x; }};
        }} }});
        var leaves = [bound, deep, fails, reads];
        function call(k, c) {{
            r.c = c; r.i = 0; c.v = 0; at = 84 + k % 12; depth = 246 + k % 9; trace = "";
            var out;
            try {{ out = r.run(c === plain ? 400 : 110); }} catch (e) {{ out = e.name; }}
            console.log(k, out, r.i, c.v, trace);
            pad(k % 5 * 700);
        }}
        for (var k = 0; k < 160; k++) call(k, {history});
    "#);
    for (name, history, hits, exits) in [
        ("graph_history_return", "k < 40 ? leaves[k & 3] : plain", 120, 40),
        ("graph_history_misses", "leaves[k & 3]", 0, 160),
        ("graph_history_hits", "k < 70 ? plain : leaves[k & 3]", 70, 90),
        ("graph_history_mixed", "k % 5 ? leaves[k & 3] : plain", 32, 128),
    ] {
        let tries = check_graph(name, &source(history), hits, exits);
        assert!(tries < hits + exits, "{name} tried every time");
    }
}

// @ref LLP 0024#11-typed-tier-2026-12-12 — ordinary code repacks an array after some stores
#[test]
fn method_graph_leaves_stores_that_repack_an_array() {
    // Ordinary code fills the first elements, so the array has its final capacity by then.
    let source = |array: &str, first: usize, value: &str| format!(r#"
        function Fill(i) {{ this.i = i; this.half = 0.5; }}
        Fill.prototype.value = function(i) {{ return {value}; }};
        Fill.prototype.run = function(a, n) {{
            while (this.i < n) {{ a[this.i] = this.value(this.i); this.i = this.i + 1; }}
            return a;
        }};
        var a = {array}, s = 0;
        for (var i = 0; i < {first}; i++) a[i] = i;
        a = new Fill({first} % 512).run(a, 512);
        for (var i = 0; i < a.length; i++) s += a[i];
        console.log(s, a.length, a[0], a[511]);
    "#);
    for value in ["i + 1", "this.half"] {
        // Only the last store of a sequential fill leaves. Filling one less finishes in the graph.
        let last = source("new Array(512)", 260, value);
        check_graph("graph_fill", &last, 0, 1);
        check_graph("graph_fill_short", &last.replace("run(a, 512)", "run(a, 511)"), 1, 0);
    }
    // An array that grows with each store leaves the graph at the first one.
    check_graph("graph_fill_append", &source("[]", 0, "i + 1"), 0, 1);
    // Every 32nd boxed number that replaces an element of an array that also holds others.
    let replaced = source("new Array(512)", 512, "this.half").replace("a[i] = i;", "a[i] = null;");
    check_graph("graph_fill_replace", &replaced, 0, 1);
    check_graph("graph_fill_replace_int", &replaced.replace("return this.half", "return i"), 1, 0);
}

// @ref LLP 0024#11-typed-tier-2026-12-12 — a constant in the script can still change later
#[test]
fn method_graph_checks_the_globals_it_folded() {
    let source = |change: &str| format!(r#"
        var STEP = 3;
        function C(v) {{ this.v = v; }}
        C.prototype.add = function() {{ this.v = this.v + STEP; }};
        C.prototype.run = function(n) {{ var i = 0; while (i < n) {{ i = i + 1; this.add(); }} return this.v; }};
        {change}
        console.log(new C(0).run(400));
    "#);
    check_graph("graph_constant", &source(""), 1, 0);
    check_graph("graph_constant_changed", &source("globalThis.STEP = 5;"), 0, 0);
}

// @ref LLP 0024#11-typed-tier-2026-12-12 — a store must not bypass what ordinary code would run
/// Packages freeze the arrays they export through a path that sets only the frozen flag, while
/// `Object.freeze` in a script sets two. `export` stands for such a package here.
#[test]
fn method_graph_leaves_arrays_frozen_by_another_module() {
    let ibc = compile_script(r#"
        function Put(a) { this.a = a; this.i = 0; }
        Put.prototype.put = function(k, v) { this.a[k] = v; };
        Put.prototype.run = function(n) {
            while (this.i < n) { this.i = this.i + 1; if (this.i > 300) this.put(2, this.i); }
            return this.i;
        };
        function exported(a) { try { return a; } catch (e) { return null; } }
        var a = exported(Object.freeze([1, 2, 3, 4])), s = new Put(a);
        try { console.log(s.run(400)); } catch (e) { console.log(e.name, s.i); }
        console.log(String(a), Object.isFrozen(a));
    "#);
    let view = ibex_bc::verify_module_header(&ibc).unwrap();
    let id = (0..view.header.num_functions).find(|&id| {
        view.string_entry(view.function_meta(id).unwrap().name_str).is_some_and(|s| s.raw == b"exported")
    }).unwrap();
    let c = ibex_aot::emit_c_module(&ibc).unwrap();
    let start = c.find(&format!("int32_t ibex_aot_fn_{id}(VmState *vm, CallFrame *fp, uint64_t *out_ret) {{")).unwrap();
    let body = start + c[start..].find('{').unwrap() + 1;
    let mut edited = c.clone();
    edited.insert_str(body, "{ uint8_t *p_ = vm->cage_base + (uint32_t)fp->regs[0]; uint32_t m_ = rd_u32(p_) & ~FLAG_ARRAY_HAS_INDEX_PROPS; memcpy(p_, &m_, 4); }");
    check_graph_c("graph_array_exported", &ibc, edited, 0, 1);
}

#[test]
fn method_graph_leaves_arrays_whose_stores_are_special() {
    let source = |setup: &str| format!(r#"
        function Put(a) {{ this.a = a; this.i = 0; }}
        Put.prototype.put = function(k, v) {{ this.a[k] = v; }};
        Put.prototype.run = function(n) {{
            while (this.i < n) {{ this.i = this.i + 1; if (this.i > 300) this.put(2, this.i); }}
            return this.i;
        }};
        var log = "", a = [1, 2, 3, 4], s;
        {setup}
        s = new Put(a);
        try {{ console.log(s.run(400)); }} catch (e) {{ console.log(e.name, s.i); }}
        console.log(String(a), log.length, log.slice(0, 30));
    "#);
    check_graph("graph_array_frozen", &source("Object.freeze(a);"), 0, 1);
    check_graph("graph_array_accessor", &source(
        "Object.defineProperty(a, 2, { get: function() { return 8; }, set: function(v) { log += v; } });",
    ), 0, 1);
    check_graph("graph_array_fixed", &source("a = [1, 2, , 4]; Object.preventExtensions(a);"), 0, 1);
    // A hole asks the prototype, which has a setter here.
    check_graph("graph_array_hole", &source(
        "a = [1, 2, , 4]; Object.defineProperty(Array.prototype, 2, { configurable: true, get: function() { return 9; }, set: function(v) { log += v; } });",
    ), 0, 1);
}
