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

// @ref LLP 0019.003#42-diagnostics-channels — expose the connected sockets
// and wait for the server to close before its caller resumes.
#[test]
fn server_cleanup_and_tcp_diagnostics() {
    check_http_client(
        "scope.mjs",
        r#"
import assert from "node:assert/strict";
import dc from "node:diagnostics_channel";
import net from "node:net";
import http from "node:http";
import {once} from "node:events";
const seen = [];
let accepted, client, listening;
dc.subscribe("net.client.socket", ({socket}) => { client = socket; });
dc.subscribe("net.server.socket", ({socket}) => {
  assert.equal(socket, accepted);
  seen.push("accepted");
});
dc.tracingChannel("net.server.listen").subscribe({
  asyncStart({server, options}) { assert.equal(options.tag, 42); listening = server; seen.push("start"); },
  asyncEnd({server}) { assert.equal(server, listening); seen.push("bound"); },
});
for (const transport of [net, http]) {
  const server = transport.createServer();
  server.on("connection", socket => { accepted = socket; });
  server.once("close", () => seen.push("closed"));
  {
    await using listener = server.listen({host:"127.0.0.1", port:0, tag:42});
    await once(server, "listening");
    const peer = net.connect(server.address().port, "127.0.0.1");
    assert.equal(peer, client);
    await once(peer, "connect");
    peer.end();
    await once(peer, "close");
  }
  assert.equal(server.listening, false);
  if (transport === net) await server[Symbol.asyncDispose]();
  else await assert.rejects(server[Symbol.asyncDispose](), {code:"ERR_SERVER_NOT_RUNNING"});
}
console.log(seen.join());
"#,
        "start,bound,accepted,closed,start,bound,accepted,closed\n",
    );
}

// @ref LLP 0019.003#5-http-server — notify the upload, response and listener in order.
#[test]
fn timeout_during_an_unfinished_upload() {
    check_http_client(
        "partial.cjs",
        r#"const http = require("node:http");
const guard = setTimeout(() => process.exit(2), 5000);
const server = http.createServer((req, res) => {
  req.setTimeout(80, socket => console.log("upload", !req.complete, req.socket === socket));
  res.on("timeout", socket => console.log("response", req.socket === socket));
});
server.on("timeout", socket => {
  console.log("server", socket.destroyed);
  socket.destroy();
  server.close(() => clearTimeout(guard));
});
server.listen(0, () => {
  const req = http.request({port:server.address().port, method:"POST"});
  req.on("error", err => console.log(err.code));
  req.write("partial");
});"#,
        "upload true true\nresponse true\nserver false\nECONNRESET\n",
    );
}

// @ref LLP 0019.003#52-http-client — remove the one-shot request listener before calling it.
#[test]
fn agent_and_request_do_not_forward_the_same_timeout_twice() {
    check_http_client(
        "expiry.cjs",
        r#"const http = require("node:http");
const guard = setTimeout(() => process.exit(2), 5000);
const server = http.createServer(() => {});
server.listen(0, () => {
  const req = http.get({port:server.address().port, timeout:5000});
  req.setTimeout(100);
  req.on("socket", socket => console.log("before", socket.listenerCount("timeout")));
  req.on("timeout", () => {
    console.log("during", req.socket.listenerCount("timeout"));
    req.destroy();
  });
  req.on("error", err => console.log(err.code));
  req.on("close", () => server.close(() => clearTimeout(guard)));
});"#,
        "before 2\nduring 1\nECONNRESET\n",
    );
}

// @ref LLP 0019.003#52-http-client — account for both peers' keep-alive deadlines.
#[test]
fn agent_shortens_idle_timeout_and_discards_short_lived_connections() {
    check_http_client(
        "agent.cjs",
        r#"const http = require("node:http");
const assert = require("node:assert/strict");
const guard = setTimeout(() => process.exit(2), 5000);
assert.throws(() => http.createServer({keepAliveTimeout: -1}), {code:"ERR_OUT_OF_RANGE"});
assert.throws(() => http.createServer({keepAliveTimeoutBuffer: null}), {code:"ERR_INVALID_ARG_TYPE"});
const server = http.createServer({keepAliveTimeout: 3250, keepAliveTimeoutBuffer: 80}, (req, res) => {
  if (req.url === "/last") res.setHeader("Keep-Alive", "timeout=1, max=10");
  res.end("ok");
});
const agent = new http.Agent({keepAlive:true, maxSockets:1, timeout:7000, agentKeepAliveTimeoutBuffer:1250});
let serial = 0;
server.on("connection", () => serial++);
function get(path) {
  const req = http.get({agent, port:server.address().port, path}, res => {
    const socket = res.socket;
    res.resume();
    socket.once("free", () => {
      console.log(path, serial, req.reusedSocket, res.headers["keep-alive"], socket.timeout, socket.destroyed);
      if (path === "/first") get("/last");
      else if (path === "/last") get("/new");
      else { agent.destroy(); server.close(() => clearTimeout(guard)); }
    });
  });
}
server.listen(0, () => get("/first"));"#,
        "/first 1 false timeout=3 1750 false\n/last 1 true timeout=1, max=10 7000 true\n/new 2 false timeout=3 1750 false\n",
    );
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
