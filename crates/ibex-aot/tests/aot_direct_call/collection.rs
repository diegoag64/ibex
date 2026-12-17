use super::*;

// @ref LLP 0031.018#indexed-collection-methods — resume before an unproved action.
#[test]
fn collection_methods_respect_aliases_rebinding_and_fuel() {
    let source = r#"
        function size() { return this.items.length; }
        function at(i) { return this.items[i]; }
        function visit() { this.sum = this.sum + 1; }
        function scan() {
            for (var i = 0; i < this.size(); i++) {
                var row = this.at(i);
                row.visit();
            }
        }
        var a = {visit:visit, sum:0};
        var group = {size:size, at:at, scan:scan, items:[a,a,a,a,a,a]};
        group.scan();
        group.scan();
        print(a.sum);
        var saved = a.visit;
        a.visit = function different() { this.sum += 7; };
        group.scan();
        print(a.sum);
        a.visit = saved;
        group.scan();
        print(a.sum);
        var b = {visit:function replace() { group.items = [a]; }};
        group.items[3] = b;
        group.scan();
        print(a.sum,group.items.length);
        group.items = [a,a,a,a,a,a];
        var reads = 0;
        group.at = function effect(i) { reads++; return this.items[i]; };
        group.scan();
        print(a.sum,reads);
        group.at = at;
        delete group.items[3];
        try { group.scan(); } catch(e) { print(e.name, a.sum); }
    "#;
    let ibc = compile_ts(source);
    check_chunks(&ibc, "collection_methods", 1, false);
    for effect in [
        "this.alias.items = this.other",
        "this.alias.at = this.other",
        "this.alias[0] = this.other",
        "this.alias.pop()",
    ] {
        let changed = compile_ts(&source.replace("this.sum = this.sum + 1", effect));
        let code = ibex_aot::emit_c_module(&changed).unwrap();
        assert!(
            !code.contains("/* indexed collection methods */"),
            "{effect}"
        );
    }
}

#[test]
fn delegated_collection_methods_require_both_paths_and_compiled_targets() {
    let source = r#"
        function Rows() { this.data = []; }
        Rows.prototype.count = function() { return this.data.length; };
        Rows.prototype.item = function(i) { return this.data[i]; };
        function Batch() { this.rows = new Rows(); }
        Batch.prototype.size = function() { return this.rows.count(); };
        Batch.prototype.at = function(i) { return this.rows.item(i); };
        Batch.prototype.walk = function() {
            for (var i = 0; i < this.size(); i++) {
                var row = this.at(i);
                row.visit();
            }
        };
        function Row() { this.n = 0; }
        Row.prototype.visit = function() { this.n = this.n + 1; };
        var b = new Batch(), r = new Row();
        for (var i = 0; i < 13; i++) b.rows.data.push(r);
        b.walk();
        b.walk();
        print(r.n);
        var original = Row.prototype.visit;
        Row.prototype.visit = function changed() { this.n += 5; };
        b.walk();
        print(r.n);
        Row.prototype.visit = original;
        b.walk();
        print(r.n);
        b.rows.count = function() { return 1; };
        b.walk();
        print(r.n);
    "#;
    let compile = |s| {
        compile_source(
            s,
            &CompileOptions {
                is_script: true,
                ..Default::default()
            },
        )
        .unwrap()
    };
    // Preserve sloppy receiver conversion in the parity case. The indexed
    // method plan requires direct receiver reads without that prologue.
    let sloppy = compile_source(source, &CompileOptions::classic_script()).unwrap();
    check_stepped_parity(&sloppy, "sloppy_collection_methods", false);
    let strict = format!(r#""use strict"; {source}"#);
    let ibc = compile(&strict);
    check_chunks(&ibc, "collection_methods", 1, false);
    let mismatch = compile(&strict.replace("this.rows.item", "this.other.item"));
    let marker = "/* indexed collection methods */";
    assert!(!ibex_aot::emit_c_module(&mismatch).unwrap().contains(marker));
    let mut mask = vec![true; analyze_module_report(&ibc).unwrap().functions.len()];
    mask[2] = false;
    let options = EmitOptions {
        compile_mask: Some(mask),
        ..Default::default()
    };
    assert!(
        !emit_c_module_with_options(&ibc, &options)
            .unwrap()
            .contains(marker)
    );
}
