#![cfg(windows)]

use std::fs;

#[test]
fn windows_terminal_redirected() {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_ibex"))
        .args([
            "-e",
            r#"
process.stdin.setRawMode(true);
console.log(process.stdin.isRaw, process.stdout.getWindowSize().join("x"));
"#,
        ])
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8(output.stdout).unwrap().trim(),
        "false 80x24"
    );
}

#[test]
fn windows_terminal_console() {
    check_console("windows_terminal_console");
}

#[test]
fn windows_terminal_ctrl_break() {
    check_console("windows_terminal_ctrl_break");
}

#[test]
fn windows_terminal_ctrl_z() {
    check_console("windows_terminal_ctrl_z");
}

#[test]
fn windows_terminal_switch_mode() {
    check_console("windows_terminal_switch_mode");
}

fn check_console(case: &str) {
    use std::io::{BufRead, BufReader};
    use std::os::windows::io::AsRawHandle;
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    use windows_sys::Win32::System::Console::*;

    // Run the console mutations in a separate hidden console, never the caller's terminal.
    const CHILD: &str = "IBEX_TEST_PRIVATE_CONSOLE";
    if std::env::var_os(CHILD).is_none() {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", case, "--nocapture"])
            .creation_flags(CREATE_NO_WINDOW)
            .env(CHILD, "1")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(stdout.contains("1 passed"), "{case} did not run: {stdout}");
        return;
    }
    let mut pid = 0;
    assert_eq!(unsafe { GetConsoleProcessList(&mut pid, 1) }, 1);
    let open = |name| {
        fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(name)
            .unwrap()
    };
    let input = open("CONIN$");
    let output = open("CONOUT$");
    let mode = || {
        let mut flags = 0;
        assert_ne!(
            unsafe { GetConsoleMode(input.as_raw_handle(), &mut flags) },
            0
        );
        flags
    };
    let original = mode();
    let mut info = CONSOLE_SCREEN_BUFFER_INFO::default();
    assert_ne!(
        unsafe { GetConsoleScreenBufferInfo(output.as_raw_handle(), &mut info) },
        0
    );
    let mut window = info.srWindow;
    let size = |w: SMALL_RECT| format!("{}x{}", w.Right - w.Left + 1, w.Bottom - w.Top + 1);
    let run = |src: &str| {
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x200;
        Command::new(env!("CARGO_BIN_EXE_ibex"))
            .creation_flags(CREATE_NEW_PROCESS_GROUP)
            .args(["-e", src])
            .stdin(input.try_clone().unwrap())
            .stdout(output.try_clone().unwrap())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap()
    };
    let send = |vk: u8, ch: u8| {
        let key = INPUT_RECORD {
            EventType: KEY_EVENT as u16,
            Event: INPUT_RECORD_0 {
                KeyEvent: KEY_EVENT_RECORD {
                    bKeyDown: 1,
                    wRepeatCount: 1,
                    wVirtualKeyCode: vk as u16,
                    uChar: KEY_EVENT_RECORD_0 {
                        UnicodeChar: ch as u16,
                    },
                    dwControlKeyState: if ch == 26 { LEFT_CTRL_PRESSED } else { 0 },
                    ..Default::default()
                },
            },
        };
        let mut written = 0;
        assert_ne!(
            unsafe { WriteConsoleInputW(input.as_raw_handle(), &key, 1, &mut written) },
            0
        );
        assert_eq!(written, 1);
    };
    if case == "windows_terminal_ctrl_break" {
        let mut child = run(r#"
process.stdin.setRawMode(true);
setTimeout(() => process.exit(42), 5000);
process.stderr.write("ready\n");
"#);
        let mut lines = BufReader::new(child.stderr.take().unwrap()).lines();
        assert_eq!(lines.next().unwrap().unwrap(), "ready");
        assert_ne!(mode(), original);
        assert_ne!(
            unsafe { GenerateConsoleCtrlEvent(CTRL_BREAK_EVENT, child.id()) },
            0
        );
        assert_eq!(child.wait().unwrap().code(), Some(0xc000013au32 as i32));
        assert_eq!(mode(), original);
        return;
    }
    if case == "windows_terminal_ctrl_z" {
        let mut child = run(r#"
process.stdin.setRawMode(true);
let count = 0;
process.stdin.on("data", b => {
  process.stderr.write(b.toString("hex") + "\n");
  if (++count === 2) process.exit(0);
});
process.stdin.on("end", () => process.exit(1));
setTimeout(() => process.exit(42), 5000);
process.stderr.write("ready\n");
"#);
        let mut lines = BufReader::new(child.stderr.take().unwrap()).lines();
        assert_eq!(lines.next().unwrap().unwrap(), "ready");
        send(b'Z', 26);
        assert_eq!(lines.next().unwrap().unwrap(), "1a");
        send(b'X', b'x');
        assert_eq!(lines.next().unwrap().unwrap(), "78");
        assert!(child.wait().unwrap().success());
        return;
    }
    if case == "windows_terminal_switch_mode" {
        let mut child = run(r#"
let step = 0;
process.stdin.on("end", () => process.exit(43));
process.stdin.on("data", b => {
  if (b.toString() === "q") process.exit(0);
  const toggle = () => {
    // A second restart can cancel console setup before the next read begins.
    const wasRaw = process.stdin.isRaw;
    if (step <= 2) {
      for (let i = 0; i < 5; i++) {
        process.stdin.setRawMode(true).setRawMode(false);
      }
    }
    process.stdin.setRawMode(!wasRaw);
    process.stderr.write(b.toString("hex") + "\n");
  };
  // Exercise a pending read in each mode, then switch inside the callback.
  if (++step <= 2) setTimeout(toggle, 20);
  else toggle();
});
setTimeout(() => process.exit(42), 5000);
process.stderr.write("ready\n");
"#);
        let mut lines = BufReader::new(child.stderr.take().unwrap()).lines();
        assert_eq!(lines.next().unwrap().unwrap(), "ready");
        send(13, 13);
        assert_eq!(lines.next().unwrap().unwrap(), "0d0a");
        for cycle in 0..16 {
            send(b'X', b'x');
            assert_eq!(
                lines.next().transpose().unwrap().as_deref(),
                Some("78"),
                "raw cycle {cycle}"
            );
            send(b'Y', b'y');
            send(13, 13);
            assert_eq!(
                lines.next().transpose().unwrap().as_deref(),
                Some("790d0a"),
                "line cycle {cycle}"
            );
        }
        send(b'Q', b'q');
        assert!(child.wait().unwrap().success());
        assert_eq!(mode(), original);
        return;
    }
    let mut child = run(r#"
const report = s => process.stderr.write(s + "\n");
process.stdin.setRawMode(true).setRawMode(true);
process.stdout.on("resize", () => report(process.stdout.columns + "x" + process.stdout.rows));
process.stdin.on("data", b => {
  process.stdin.setRawMode(false);
  report(b.toString() + " " + process.stdin.isRaw);
  process.stdin.setRawMode(true);
  process.exit(0);
});
setTimeout(() => process.exit(42), 5000);
report(process.stdin.isRaw + " " + process.stdout.getWindowSize().join("x"));
"#);
    let mut lines = BufReader::new(child.stderr.take().unwrap()).lines();
    let mut next = || lines.next().unwrap().unwrap();
    assert_eq!(next(), format!("true {}", size(window)));
    assert_eq!(
        mode() & (ENABLE_LINE_INPUT | ENABLE_ECHO_INPUT | ENABLE_PROCESSED_INPUT),
        0
    );
    window.Right -= 2;
    assert_ne!(
        unsafe { SetConsoleWindowInfo(output.as_raw_handle(), 1, &window) },
        0
    );
    assert_eq!(next(), size(window));
    send(b'X', b'x');
    assert_eq!(next(), "x false");
    assert!(child.wait().unwrap().success());
    assert_eq!(mode(), original);
    let failed = run("process.stdin.setRawMode(true); throw Error('test');")
        .wait_with_output()
        .unwrap();
    assert!(!failed.status.success());
    assert_eq!(mode(), original);
}
