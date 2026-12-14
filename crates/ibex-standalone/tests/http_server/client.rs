use super::{TempDir, ibex_bin};
use std::process::Command;

// @ref LLP 0019.003#52-http-client — run the same applications against the standalone source and stub hosts.
pub(super) fn check_http_client(name: &str, script: &str, expected: &str) {
    let dir = TempDir::new("http_client");
    let entry = dir.path().join(name);
    let exe = dir.path().join("client");
    std::fs::write(&entry, script).unwrap();
    let build = Command::new(ibex_bin())
        .args([
            "build",
            "--bundler",
            "native",
            "--stub",
            env!("CARGO_BIN_EXE_ibex-stub"),
        ])
        .arg(&entry)
        .arg("-o")
        .arg(&exe)
        .output()
        .unwrap();
    assert!(build.status.success(), "{build:?}");
    for result in [
        Command::new(ibex_bin())
            .current_dir(dir.path())
            .arg(&entry)
            .output(),
        Command::new(&exe).current_dir(dir.path()).output(),
    ] {
        let out = result.unwrap();
        assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
        assert_eq!(String::from_utf8(out.stdout).unwrap(), expected);
    }
}

// @ref LLP 0019.003#51-duplex-tcp — paths have no IP endpoints and are owned only until close.
#[cfg(unix)]
#[test]
fn unix_socket_echo_and_path_ownership() {
    check_http_client(
        "pipe.cjs",
        r#"
const assert = require("node:assert/strict");
const net = require("node:net");
const fs = require("node:fs");
const timer = setTimeout(() => process.exit(2), 7000);
const body = Buffer.alloc(262147, "abcd");
const path = "./echo.sock";
const server = net.createServer({allowHalfOpen:true}, peer => {
  assert.deepEqual(peer.address(), {});
  assert.equal(peer.remoteAddress, undefined);
  peer.pipe(peer);
});
server.listen(path, () => {
  assert.equal(server.address(), path);
  assert(fs.existsSync(path));
  net.createServer().once("error", e => {
    assert.equal(e.code, "EADDRINUSE");
    assert.equal(e.address, path);
    const client = net.connect({path, lookup() { assert.fail("unexpected DNS lookup"); }});
    const parts = [];
    client.on("data", chunk => parts.push(chunk));
    client.on("end", () => {
      assert(Buffer.concat(parts).equals(body));
      fs.unlinkSync(path);
      fs.writeFileSync(path, "replacement");
      server.close(() => {
        assert.equal(fs.readFileSync(path, "utf8"), "replacement");
        fs.unlinkSync(path);
        net.connect(path).once("error", err => {
          assert.equal(err.code, "ENOENT");
          assert.equal(err.message, "connect ENOENT " + path);
          assert.equal(err.syscall, "connect");
          clearTimeout(timer);
          console.log("echoed");
        });
      });
    });
    client.end(body);
  }).listen({path});
});"#,
        "echoed\n",
    );
}

// @ref LLP 0019.003#51-duplex-tcp — full disconnect before automatic half-close.
#[cfg(unix)]
#[test]
fn unix_peer_disconnect_completes_the_writer() {
    check_http_client(
        "disconnect.cjs",
        r#"
const net = require('node:net');
const server = net.createServer(peer => {
  peer.resume();
  peer.on('finish', () => console.log('finish'));
  peer.on('close', hadError => console.log('close', hadError));
});
server.listen('./disconnect.sock', () => {
  const client = net.connect('./disconnect.sock', () => {
    client.destroy();
    server.close();
  });
});"#,
        "finish\nclose false\n",
    );
}

// @ref LLP 0019.003#52-http-client — pool by socket path independently of the URL and Host.
#[cfg(unix)]
#[test]
fn unix_http_pool_and_keep_alive() {
    check_http_client(
        "local.mjs",
        r#"
import http from "node:http";
import fs from "node:fs";
import assert from "node:assert/strict";
import { once } from "node:events";
const timer = setTimeout(() => process.exit(2), 7000);
const agent = new http.Agent({keepAlive:true, maxSockets:1});
async function check(socketPath) {
  const server = http.createServer((req,res) => {
    assert.deepEqual(req.socket.address(), {});
    let body = "";
    req.on("data", b => body += b).on("end", () => res.end(socketPath + req.url + body));
  });
  server.listen({path:socketPath});
  await once(server,"listening");
  assert.equal(server.address(), socketPath);
  const post = i => new Promise((resolve,reject) => {
    const path = "/post?id=" + i;
    const req = http.request({agent, socketPath, path, method:"POST"}, res => {
      let data = "";
      res.on("data", b => data += b).on("end", () => {
        assert.equal(data, socketPath + path + "hello");
        resolve(req.socket);
      });
    });
    req.on("error", reject);
    req.end("hello");
  });
  const sockets = await Promise.all([post(1),post(2),post(3)]);
  assert(sockets[0] && sockets[0] === sockets[1] && sockets[1] === sockets[2]);
  const count = await new Promise((resolve,reject) =>
    server.getConnections((err,n) => err ? reject(err) : resolve(n)));
  assert.equal(count, 1);
  await new Promise(resolve => server.close(resolve));
  assert(!fs.existsSync(socketPath));
}
await Promise.all([check("red.sock"), check("blue.sock")]);
agent.destroy();
clearTimeout(timer);
console.log("reused");"#,
        "reused\n",
    );
}
