use super::*;

#[test]
fn terminal_capabilities_and_cursor_writes() {
    let result = run_cli_js(
        r#"
const {WriteStream, isatty} = globalThis.__ibex_node_modules["node:tty"];
const rl = globalThis.__ibex_node_modules["node:readline"];
const proto = WriteStream.prototype;
const env = {TERM:"xterm-256color"};
const checks = [
  proto.getColorDepth({TERM:"dumb"}), proto.getColorDepth({TERM:"xterm"}),
  proto.getColorDepth(env), proto.getColorDepth({COLORTERM:"truecolor"}),
  proto.hasColors({FORCE_COLOR:"0"}), proto.hasColors(256, env), proto.hasColors(257, env),
  isatty("1"), isatty(0.5), process.stdin.fd, process.stdout.fd, process.stderr.fd
];
const out = [];
const stream = {write(text, done) {out.push(text); done?.(); return false;}};
let callbacks = 0;
const done = () => callbacks++;
checks.push(rl.cursorTo(stream, 2, 0, done), rl.moveCursor(stream, -2, 3, done),
  rl.clearLine(stream, -1, done), rl.clearScreenDown(stream, done),
  rl.moveCursor(stream, 0, 0, done));
for (const check of [() => proto.hasColors(1), () => proto.hasColors("16"),
    () => new WriteStream(-1), () => rl.cursorTo(stream, undefined, 1),
    () => rl.clearLine(stream, 0, null)]) {
  try { check(); } catch (err) { checks.push(err.code); }
}
checks.push(callbacks);
process.nextTick(() => {globalThis.__p6_out = [...checks, callbacks, out.join("")].join(",");});
"#,
    );
    assert_eq!(
        result,
        concat!(
            "1,4,8,24,false,true,false,false,false,0,1,2,false,false,false,false,true,",
            "ERR_OUT_OF_RANGE,ERR_INVALID_ARG_TYPE,ERR_INVALID_FD,ERR_INVALID_CURSOR_POS,",
            "ERR_INVALID_ARG_TYPE,4,5,\x1b[1;3H\x1b[2D\x1b[3B\x1b[1K\x1b[0J"
        )
    );
}

#[cfg(all(unix, feature = "builder"))]
#[test]
fn terminal_streams_follow_the_attached_descriptors() {
    use std::process::Command;

    let (_master, slave) = open_test_pty(Some(libc::winsize {
        ws_row: 39,
        ws_col: 113,
        ws_xpixel: 0,
        ws_ypixel: 0,
    }));
    let output = crate::compat::trusted(Command::new(env!("CARGO_BIN_EXE_ibex")))
        .stdin(slave.try_clone().unwrap())
        .stdout(slave)
        .args([
            "-e",
            r#"
const {ReadStream, WriteStream, isatty} = require("node:tty");
const output = new WriteStream(1);
output.cursorTo(1,2);
process.stderr.write(JSON.stringify([
  isatty(0), isatty(1), isatty(2), process.stdin instanceof ReadStream,
  process.stdout instanceof WriteStream, process.stderr instanceof WriteStream,
  new ReadStream(0) instanceof ReadStream, output instanceof WriteStream,
  output.getWindowSize(), process.stdout.getWindowSize(),
  output.write("ok")
]));
"#,
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{:?}", output);
    assert_eq!(
        String::from_utf8(output.stderr).unwrap(),
        "[true,true,false,true,true,false,true,true,[113,39],[113,39],true]"
    );
}
