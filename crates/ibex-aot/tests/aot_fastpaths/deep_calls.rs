use super::*;

/// Calls through natives keep their result and fuel at every depth up to the native limit, and
/// end with a `RangeError` above it.
#[test]
fn aot_deep_calls_through_natives_parity_ubsan() {
    let functions = r##"
const viaMap = n => n === 0 ? 0 : 1 + [n].map(x => viaMap(x - 1))[0];
const viaSome = n => n === 0 || [n].some(x => viaSome(x - 1));
function viaCall(n) { return n === 0 ? 0 : 1 + viaCall.call(null, n - 1); }
function viaApply(n) { return n === 0 ? 0 : 1 + viaApply.apply(null, [n - 1]); }
"##;
    let below = "let out = \"\"; for (const n of [1, 62, 63, 64, 65, 130, 200]) out += [viaMap(n), viaSome(n), viaCall(n), viaApply(n)] + \";\"; print(out);";
    super::in_op::check_parity("deep_calls", &format!("{functions}{below}"));

    let above = "for (const f of [viaMap, viaSome, viaCall, viaApply]) try { f(300); print(\"no error\"); } catch (e) { print(e.name); }";
    let dir = TempDir::new("deep_calls_limit");
    let bin = dir.path().join("limit").with_extension(EXE_EXTENSION);
    let options = CompileAotOptions { rt_lib_path: Some(ensure_aot_rt_lib()), ..Default::default() };
    compile_aot_binary(&compile_js(&format!("{functions}{above}")), &bin, &options).unwrap();
    let out = Command::new(&bin).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout).split_whitespace().collect::<Vec<_>>(), ["RangeError"; 4]);
}
