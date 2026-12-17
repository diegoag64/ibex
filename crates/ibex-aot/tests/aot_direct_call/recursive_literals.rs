use super::*;

fn script(source: &str) -> Vec<u8> {
    compile_source(
        source,
        &CompileOptions {
            is_script: true,
            ..Default::default()
        },
    )
    .unwrap()
}

#[test]
fn recursive_literals_preserve_identity_effects_and_fuel() {
    let source = r#"
        function make(n, text) {
            if (n == 0) return {text: "<" + text + ">", flag: true, a: [17, 8], b: [3], n: 17};
            return {left: make(n-1,text), mid: make(n-1,text), right: make(n-1,text), count: 3};
        }
        for (var i=0; i<3; ++i) {
            var tree = make(3,"abc");
            var a = tree.mid.left.right, b = tree.left.left.right;
            a.a[0] = 77;
            b.b[0] = 12;
            console.log(a === b, a.a === b.a, a.text, b.text, a.b[0], b.a[0]);
            var shallow = make(1, "z");
            console.log(a.n, b.flag, tree.mid.count, shallow.right.text, shallow.count);
        }
        var calls = 0;
        var tag = {toString: function(){return "dynamic" + ++calls;}};
        console.log(make(2,tag).right.mid.text, calls);
        var original = make;
        make = function(n,s){return s+n+ ++calls;};
        console.log(original(3,"alt").mid,calls);
    "#;
    let ibc = script(source);
    let marker = "recursive literal builder";
    assert!(ibex_aot::emit_c_module(&ibc).unwrap().contains(marker));
    check_stepped_parity(&ibc, "recursive_literals", true);

    for changed in [
        source.replace("[17, 8]", "[-0, 8]"),
        source.replace("if (n == 0)", "calls++; if (n == 0)"),
        source.replace("n-1,text", "n-1,text+'!'"),
    ] {
        assert!(
            !ibex_aot::emit_c_module(&script(&changed))
                .unwrap()
                .contains(marker)
        );
    }
}

#[test]
fn surviving_recursive_groups_keep_distinct_arrays_and_young_edges() {
    // Keep enough trees alive to promote a full nursery, then repeatedly
    // replace them. The old roots must retain later stores of young objects.
    let source = r#"
        function build(depth, tag) {
            if (depth == 0) return {a:[1,2,3,4,5], name:"["+tag+"]"};
            return {left:build(depth-1,tag), right:build(depth-1,tag)};
        }
        var keep=[], i;
        for (i=0;i<6000;i++) {
            var k=i%1152, tree=build(5,"item"+i);
            var a=tree.left.right.left.right.left.a;
            a[0]=i;
            a[1]={index:i};
            a[2]=i+0.25;
            a.push(6);
            tree.extra={value:i+1};
            keep[k]=tree;
        }
        var sum=0;
        for (i=0;i<keep.length;i++) {
            var root=keep[i], leaf=root.left.right.left.right.left;
            if (leaf.name!="["+ "item"+(root.extra.value-1)+"]" ||
                leaf.a[0]!=root.extra.value-1 || leaf.a[1].index!=leaf.a[0] ||
                leaf.a[2]!=leaf.a[0]+0.25 || leaf.a[4]!=5 || leaf.a[5]!=6 ||
                root.left.right.left.right.right.a[0]!=1)
                throw Error("tree identity or relocation");
            sum+=root.extra.value;
        }
        console.log(sum);
    "#;
    let ibc = script(source);
    assert!(
        ibex_aot::emit_c_module(&ibc)
            .unwrap()
            .contains("recursive literal builder")
    );
    let dir = TempDir::new("surviving_groups");
    let bin = dir.path().join("groups");
    compile_aot_binary(
        &ibc,
        &bin,
        &CompileAotOptions {
            rt_lib_path: Some(ensure_aot_rt_lib()),
            ubsan: true,
            ..Default::default()
        },
    )
    .unwrap();
    let expected = (6000 - 1152 + 1..=6000).sum::<usize>();
    let out = Command::new(&bin)
        .args(["--max-heap-mb", "16", "--stats"])
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{err}");
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        expected.to_string()
    );
    let major = err
        .split_whitespace()
        .find_map(|s| s.strip_prefix("major_gcs="))
        .unwrap();
    assert!(major.parse::<u64>().unwrap() > 0, "{err}");
}
