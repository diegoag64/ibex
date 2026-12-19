use super::*;

/// `in` uses the interpreter's cached own/prototype/absent probe, and `for..in` boxing
/// (`Object.assign` with no sources) and array rest use the shared builtin fast paths.
#[test]
fn aot_in_for_in_and_iter_rest_parity_ubsan() {
    let src = r##"
const proto = { inherited: 1 };
function make(i) { const o = Object.create(proto); o.a = i; o.b = i + 1; if (i & 1) o.c = 0; return o; }
const bare = Object.create(null); bare.z = 1;
const withGetter = { get g() { return 1; } };
function probe(o) {
    let s = "";
    for (const k of ["a", "b", "c", "inherited", "missing", "toString", "z", "g"]) s += (k in o) ? 1 : 0;
    return s;
}
function keys(o) {
    let s = "";
    for (const k in o) { s += k; if (k === "a") delete o.b; }
    return s;
}
function rest(it) { const [x, ...r] = it; return x + ":" + r.join(","); }
let out = "";
for (let i = 0; i < 40; i++) {
    const o = make(i);
    out += probe(o) + probe(bare) + probe(withGetter) + keys(o) + keys("hi") + "|";
}
print(out + rest([1, 2, 3]) + rest(new Set([4, 5])));
"##;
    check_parity("in_op", src);
}

/// Compare output and fuel with the interpreter, also under GC stress and with a pause every 7 ticks.
pub(super) fn check_parity(name: &str, src: &str) {
    let (dir, rt) = (TempDir::new(name), ensure_aot_rt_lib());
    let ibc = compile_js(src);
    let (interp_out, interp_fuel) = run_interpreted(&ibc);
    let bin = dir.path().join(name).with_extension(EXE_EXTENSION);
    compile_aot_binary(
        &ibc,
        &bin,
        &CompileAotOptions {
            rt_lib_path: Some(rt),
            ubsan: true,
            ..Default::default()
        },
    )
    .unwrap();
    for (args, gc_stress) in [(&["--print-fuel"][..], false), (&[][..], true), (&["--step-fuel", "7"][..], false)] {
        let mut cmd = Command::new(&bin);
        cmd.args(args);
        if gc_stress {
            cmd.env("IBEX_GC_STRESS", "1");
        }
        let out = cmd.output().unwrap();
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{stderr}");
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), interp_out);
        if args == ["--print-fuel"] {
            assert!(stderr.contains(&interp_fuel.to_string()), "fuel {interp_fuel} not in {stderr}");
        }
    }
}
