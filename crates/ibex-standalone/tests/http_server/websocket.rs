//! @ref LLP 0019.003#52-http-client — an independent peer observes both
//! the opening headers and the close frame sent by each standalone client.
use super::check_http_client;
#[cfg(feature = "workers")]
use super::{TempDir, ibex_bin};
use std::net::TcpListener;
use std::thread;
use std::time::Duration;
use tokio_tungstenite::tungstenite::{
    Message, accept_hdr,
    handshake::server::{Request, Response},
};

fn peers() -> (String, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("ws://{}/", listener.local_addr().unwrap());
    let task = thread::spawn(move || {
        let mut peers = Vec::new();
        for _ in 0..2 {
            let (stream, _) = listener.accept().unwrap();
            peers.push(thread::spawn(move || {
                stream
                    .set_read_timeout(Some(Duration::from_secs(10)))
                    .unwrap();
                let mut label = String::new();
                let mut socket = accept_hdr(stream, |req: &Request, mut res: Response| {
                    label = req.uri().path()[1..].to_owned();
                    let offered = &req.headers()["sec-websocket-protocol"];
                    let selected = if label.is_empty() {
                        assert_eq!(offered, "echo.v2, echo.v1");
                        assert_eq!(req.headers()["x-label"], "beta");
                        "echo.v1"
                    } else {
                        assert_eq!(offered, "chat.v1");
                        "chat.v1"
                    };
                    res.headers_mut()
                        .insert("sec-websocket-protocol", selected.parse().unwrap());
                    Ok(res)
                })
                .unwrap();
                loop {
                    match socket.read().unwrap() {
                        Message::Close(frame) => {
                            let frame = frame.unwrap();
                            let (code, reason) = if label.is_empty() {
                                (3123, "bye 😃")
                            } else {
                                (3005, label.as_str())
                            };
                            assert_eq!(u16::from(frame.code), code);
                            assert_eq!(frame.reason.as_str(), reason);
                            let _ = socket.flush();
                            break;
                        }
                        data => socket.send(data).unwrap(),
                    }
                }
            }));
        }
        for peer in peers {
            peer.join().unwrap();
        }
    });
    (url, task)
}

#[test]
fn http_constructors_and_ordered_writes_in_source_and_package() {
    let (url, server) = peers();
    let script = r#"
import assert from 'node:assert/strict';
import http, {WebSocket, MessageEvent, CloseEvent} from 'node:http';
assert.equal(globalThis.WebSocket,WebSocket);
assert.equal(globalThis.MessageEvent,MessageEvent);
assert.equal(globalThis.CloseEvent,CloseEvent);
assert.throws(() => new WebSocket("ADDRESS",["chat","CHAT"]),{name:"SyntaxError"});
globalThis.WebSocket = class {};
assert.equal(http.WebSocket,WebSocket);
const w = new WebSocket("ADDRESS",{protocols:["echo.v2","echo.v1"],headers:{"x-label":"beta"}});
w.binaryType = "arraybuffer";
const seen = [];
w.onerror = e => { throw e.error; };
w.onopen = () => {
  assert.equal(w.protocol,"echo.v1");
  assert.equal(w.send("yo😀"),undefined);
  assert.equal(w.bufferedAmount,6);
  w.send(new Blob(["first"]));
  const bytes = Uint8Array.of(0,65,66,0);
  w.send(bytes.subarray(1,3));
  bytes.fill(255);
  w.send("last");
  assert.equal(w.bufferedAmount,17);
};
w.onmessage = e => {
  assert.ok(e instanceof MessageEvent);
  const value = typeof e.data === "string" ? e.data : new TextDecoder().decode(e.data);
  seen.push(value);
  if (value === "last") w.close(3123,"bye 😃");
};
w.onclose = e => {
  assert.ok(e instanceof CloseEvent);
  assert.deepEqual(seen,["yo😀","first","AB","last"]);
  assert.equal(w.bufferedAmount,0);
  assert.equal(w.readyState,WebSocket.CLOSED);
  assert.deepEqual([e.wasClean,e.code,e.reason],[true,3123,"bye 😃"]);
  console.log("ok");
};
setTimeout(() => { throw Error("socket timeout") },8000).unref();
"#;
    check_http_client("client.mjs", &script.replace("ADDRESS", &url), "ok\n");
    server.join().unwrap();
}

#[test]
fn close_during_open_does_not_wait_for_a_handshake() {
    // Keep a listener alive without ever replying to the handshake.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("ws://{}/", listener.local_addr().unwrap());
    let script = r#"
const { WebSocket, CloseEvent } = require("http");
const assert = require("assert/strict");
const w = new WebSocket("ADDRESS");
let failed = 0;
w.onopen = () => assert.fail("unexpected open");
w.onerror = e => {
  assert.ok(e instanceof ErrorEvent && e.error instanceof TypeError);
  assert.equal(w.readyState,WebSocket.CLOSED);
  failed++;
};
w.onclose = e => {
  assert.ok(e instanceof CloseEvent);
  assert.equal(failed,1);
  assert.deepEqual([e.code,e.reason,e.wasClean],[1006,"",false]);
  console.log("cancelled");
};
w.close();
assert.equal(w.readyState,WebSocket.CLOSING);
setTimeout(() => { throw Error("close timed out") },5000).unref();
"#;
    check_http_client("cancel.cjs", &script.replace("ADDRESS", &url), "cancelled\n");
}

#[cfg(feature = "workers")]
#[test]
fn workers_can_use_the_same_socket_number_concurrently() {
    let (url, server) = peers();
    let dir = TempDir::new("worker_websockets");
    let script = r#"
const {Worker, isMainThread, parentPort, workerData} = require("node:worker_threads");
const assert = require("node:assert/strict");
const {WebSocket,MessageEvent,CloseEvent} = require("node:http");
if (isMainThread) {
  let ready = 0, done = 0;
  const workers = ["one","two"].map(label => new Worker(__filename,{workerData:{url:process.argv[2],label}}));
  for (const worker of workers) {
    worker.on("message",msg => {
      if (msg === "ready" && ++ready === 2) for (const item of workers) item.postMessage("go");
    });
    worker.on("exit",code => {assert.equal(code,0); if (++done === 2) console.log("ok")});
  }
} else {
  const {url,label}=workerData;
  const w = new WebSocket(url+label,"chat.v1");
  let seen = 0;
  w.onerror = e => { throw e.error; };
  w.onopen = () => {
    assert.equal(w.protocol,"chat.v1");
    parentPort.on("message",() => {for(let i=0;i<32;i++) w.send(label+i);});
    parentPort.postMessage("ready");
  };
  w.onmessage = e => {
    assert.ok(e instanceof MessageEvent);
    assert.equal(e.data,label+seen);
    if (++seen===32) w.close(3005,label);
  };
  w.onclose = e => {
    assert.ok(e instanceof CloseEvent);
    assert.equal(seen,32);
    assert.equal(e.code,3005);
    assert.equal(e.reason,label);
    assert.equal(e.wasClean,true);
    parentPort.close();
  };
}
setTimeout(() => {throw Error("worker timeout")},8000).unref();
"#;
    let file = dir.path().join("workers.cjs");
    std::fs::write(&file, script).unwrap();
    let out = crate::compat::trusted(std::process::Command::new(ibex_bin()))
        .arg(&file)
        .arg(url)
        .output()
        .unwrap();
    assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
    assert_eq!(out.stdout, b"ok\n");
    server.join().unwrap();
}
