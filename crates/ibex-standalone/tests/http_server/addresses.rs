//! @ref LLP 0019.003#51-duplex-tcp — use real loopback sockets and
//! deterministic lookups in both source and packaged applications.
use super::check_http_client;

// @ref LLP 0019.003#5-http-server — abort cancels a pending bind or drains an active listener.
#[test]
fn listen_options_and_cancellation() {
    check_http_client(
        "listen_options.mjs",
        r#"
import assert from "node:assert/strict";
import http from "node:http";
import net from "node:net";
import {once, getEventListeners} from "node:events";
const host = "127.0.0.1";
const guard = setTimeout(() => { throw Error("server did not close"); }, 7000);
for (const transport of [net, http]) {
  const server = transport.createServer();
  assert.throws(() => server.listen({port:0, signal:{}}), {code:"ERR_INVALID_ARG_TYPE"});
  for (const before of [true, false]) {
    const ac = new AbortController();
    if (before) ac.abort();
    const closed = once(server, "close");
    server.listen({port:0, host, signal:ac.signal}, () => assert.fail("cancelled listen"));
    assert.equal(server.address(), null);
    ac.abort();
    await closed;
    assert.equal(server.listening, false);
    assert.equal(getEventListeners(ac.signal, "abort").length, 0);
  }
  const old = new AbortController();
  const reusable = transport.createServer();
  reusable.listen({port:0, host, signal:old.signal, backlog:16, ipv6Only:false});
  await once(reusable, "listening");
  await new Promise(resolve => reusable.close(resolve));
  assert.equal(getEventListeners(old.signal, "abort").length, 0);
  await new Promise(resolve => reusable.listen(0, host, 32, resolve));
  old.abort();
  assert.equal(reusable.address().address, host);
  const other = transport.createServer();
  const failed = once(other, "error");
  const port = reusable.address().port;
  other.listen({port, host, backlog:8});
  const [err] = await failed;
  assert.equal(err.code, "EADDRINUSE");
  assert.equal(err.port, port);
  assert.equal(err.address, host);
  await new Promise(resolve => reusable.close(resolve));
}
const controller = new AbortController();
const server = http.createServer((req, res) => {
  res.setHeader("Connection", "close");
  controller.abort();
  assert.equal(server.listening, false);
  setImmediate(() => res.end("drained"));
});
server.listen({host, port:0, signal:controller.signal, backlog:32, application:true});
await once(server, "listening");
const closed = once(server, "close");
const reply = await fetch("http://127.0.0.1:" + server.address().port);
assert.equal(await reply.text(), "drained");
await closed;
assert.equal(getEventListeners(controller.signal, "abort").length, 0);
await new Promise(resolve => server.listen(0, 16, resolve));
await new Promise(resolve => server.close(resolve));
clearTimeout(guard);
console.log("ok");
"#,
        "ok\n",
    );
}

#[cfg(any(target_os = "macos", target_os = "linux", target_os = "freebsd"))]
#[test]
fn listen_with_port_reuse() {
    check_http_client(
        "reuse_port.mjs",
        r#"
import assert from "node:assert/strict";
import net from "node:net";
import http from "node:http";
import {once} from "node:events";
const opts = {port:0, host:"127.0.0.1", reusePort:true};
for (const transport of [net, http]) {
  const first = transport.createServer();
  if (process.platform === "darwin") {
    first.listen(opts);
    const [err] = await once(first, "error");
    assert.equal(err.code, "ENOTSUP");
    assert.equal(err.errno, -45);
    assert.equal(err.syscall, "listen");
    assert.equal(err.address, opts.host);
    assert.equal(first.listening, false);
    continue;
  }
  first.listen(opts);
  await once(first, "listening");
  const second = transport.createServer();
  second.listen({...opts, port:first.address().port});
  await once(second, "listening");
  assert.deepEqual(first.address(), second.address());
  await Promise.all([first,second].map(server => new Promise(resolve => server.close(resolve))));
}
console.log("ok");
"#,
        "ok\n",
    );
}

#[test]
fn address_and_rule_round_trip() {
    check_http_client(
        "net_addresses.mjs",
        r#"
import assert from "node:assert/strict";
import {BlockList, SocketAddress} from "node:net";
const v6 = SocketAddress.parse("[::ffff:7f00:1]:8080");
assert.ok(SocketAddress.isSocketAddress(v6));
assert.deepEqual(v6.toJSON(),{address:"::ffff:127.0.0.1",family:"ipv6",port:8080,flowlabel:0});
assert.equal(SocketAddress.parse("192.168.257:1").address,"192.168.1.1");
assert.equal(SocketAddress.parse("localhost:80"),undefined);
const addr = new SocketAddress({address:"2001:db8::3",family:"IPv6",flowlabel:42});
const block = new BlockList();
block.addRange("127.0.0.1","127.0.0.10");
block.addSubnet(addr,126);
assert.ok(block.check(v6));
assert.ok(block.check("2001:db8::","ipv6"));
assert.ok(!block.check("2001:db8::4","ipv6"));
const duplicate = new BlockList();
duplicate.fromJSON(JSON.stringify(block));
assert.ok(duplicate.check(v6));
assert.ok(duplicate.check(addr));
assert.throws(()=>block.addSubnet(addr,129),{code:"ERR_OUT_OF_RANGE"});
assert.throws(()=>new SocketAddress({port:65536}),{code:"ERR_SOCKET_BAD_PORT"});
const copy = structuredClone({addr,block,other:block});
assert.ok(BlockList.isBlockList(copy.block));
assert.equal(copy.other,copy.block);
assert.notEqual(copy.block,block);
assert.deepEqual(copy.addr.toJSON(),addr.toJSON());
copy.block.addAddress("10.0.0.2");
assert.ok(block.check("10.0.0.2"));
console.log("ok");
"#,
        "ok\n",
    );
}

#[test]
fn http_data_listener_observes_the_original_request_once() {
    check_http_client(
        "observe.mjs",
        r#"
import assert from "node:assert/strict";
import http from "node:http";
import net from "node:net";

const wire = "POST / HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nContent-Length: 5\r\n\r\nhello";
let observed = "", body = "";
const server = http.createServer((req,res)=>{
  req.setEncoding("utf8");
  req.on("data",text=>body+=text);
  req.on("end",()=>{
    assert.equal(observed,wire);
    assert.equal(body,"hello");
    res.end("accepted");
  });
});
server.listen(0,"127.0.0.1",()=>{
  server.on("connection",s=>s.on("data",bytes=>{
    assert.ok(Buffer.isBuffer(bytes));
    observed += bytes.toString();
  }));
  const socket = net.connect(server.address().port,"127.0.0.1");
  socket.write(wire);
  let reply = "";
  socket.on("data",b=>reply+=b);
  socket.on("end",()=>{
    assert.ok(reply.endsWith("accepted"));
    server.close(()=>console.log("ok"));
  });
});
"#,
        "ok\n",
    );
}

#[test]
fn retry_preserves_the_request_body() {
    check_http_client(
        "net_handoff.mjs",
        r#"
import assert from "node:assert/strict";
import {createServer,request} from "node:http";
const attempts = [], failures = [];
const server = createServer((req,res) => {
  let text = "";
  req.setEncoding("utf8");
  req.on("data",s=>text+=s);
  req.on("end",()=>res.end("got "+text));
});
server.listen(0,"127.0.0.1",()=>{
  const port = server.address().port;
  const req = request({
    host:"localhost",port,method:"POST",autoSelectFamily:true,agent:false,
    lookup(host,opts,cb) {
      assert.ok(opts.all);
      setImmediate(()=>cb(null,[{address:"::1",family:6},{address:"::1",family:6},{address:"127.0.0.1",family:4}]));
    },
  },res=>{
    let reply = "";
    res.setEncoding("utf8");
    res.on("data",part=>reply+=part);
    res.on("end",()=>{
      assert.equal(reply,"got abc");
      assert.deepEqual(attempts,[["::1",port,6],["127.0.0.1",port,4]]);
      assert.deepEqual(failures,["::1"]);
      assert.deepEqual(req.socket.autoSelectFamilyAttemptedAddresses,["::1:"+port,"127.0.0.1:"+port]);
      server.close(()=>console.log("ok"));
    });
  });
  req.on("socket",s=>{
    s.on("connectionAttempt",(...event)=>attempts.push(event));
    s.on("connectionAttemptFailed",(ip,p,f,err)=>{
      assert.equal(err.address,ip);
      assert.equal(err.port,p);
      failures.push(ip);
    });
  });
  req.write("ab");
  req.end("c");
});
"#,
        "ok\n",
    );
}

#[test]
fn failed_attempts_keep_the_resolved_addresses() {
    check_http_client(
        "net_refuse.mjs",
        r#"
import assert from "node:assert/strict";
import {createServer,connect} from "node:net";
const server = createServer();
server.listen(0,"127.0.0.1",()=>{
  const port = server.address().port;
  server.close(()=>{
    const seen = [];
    const socket = connect({
      port,host:"test.invalid",autoSelectFamily:true,
      lookup(host,opts,cb) {
        process.nextTick(cb,null,[{address:"127.0.0.1",family:4},{address:"::1",family:6}]);
      }
    });
    socket.on("connectionAttemptFailed",(ip,p,f,e)=>seen.push([ip,e.code]));
    socket.on("error",err=>{
      assert.ok(err instanceof AggregateError);
      assert.equal(err.code,"ECONNREFUSED");
      assert.deepEqual(seen.map(x=>x[0]),["127.0.0.1","::1"]);
      assert.deepEqual(err.errors.map(e=>[e.address,e.code]),seen);
      assert.equal(err.errors[0].message,"connect ECONNREFUSED 127.0.0.1:"+port);
    });
    socket.on("close",hadError=>{
      assert.ok(hadError);
      assert.equal(seen.length,2);
      console.log("ok");
    });
  });
});
"#,
        "ok\n",
    );
}

#[test]
fn blocked_lookup_and_server_peer() {
    check_http_client(
        "net_block.mjs",
        r#"
import assert from "node:assert/strict";
import net,{BlockList} from "node:net";
import http from "node:http";
const blocked = new BlockList();
blocked.addSubnet("127.0.0.0",8);
const server = net.createServer({blockList:blocked},()=>assert.fail("disallowed peer"));
server.listen(0,"127.0.0.1",()=>{
  const port = server.address().port;
  const req = http.request({host:"localhost",port,family:4,
    lookup(name,opts,cb) {cb(null,"127.0.0.1",4)},
    createConnection(opts) {return net.connect({...opts,blockList:blocked})},
  });
  req.on("error",err=>{
    assert.equal(err.code,"ERR_IP_BLOCKED");
    net.connect({host:"127.0.0.1",port}).on("close",()=>{
      server.close(()=>console.log("ok"));
    });
  });
  req.end();
});
"#,
        "ok\n",
    );
}

// @ref LLP 0019.003#45-worker-threads — worker startup and return traffic
// both carry the same live rules. Workers require the source loader.
#[cfg(feature = "workers")]
#[test]
fn shared_rules_across_workers() {
    use super::{Command, TempDir, ibex_bin};
    let dir = TempDir::new("shared_rules");
    let path = dir.path().join("worker.mjs");
    std::fs::write(
        &path,
        r#"
import assert from "node:assert/strict";
import {Worker} from "node:worker_threads";
import {BlockList,SocketAddress} from "node:net";
const block = new BlockList(), addr = SocketAddress.parse("[::1]:7");
block.addAddress("127.0.0.1");
const worker = new Worker(`
  const {parentPort,workerData:{a,b,addr}}=require("node:worker_threads");
  const assert=require("node:assert/strict");
  assert.equal(a,b);
  assert.ok(a.check("127.0.0.1"));
  a.addAddress(addr);
  parentPort.on("message",other=>{
    assert.ok(other.check("127.0.0.2"));
    b.addSubnet("10.0.0.1",8);
    parentPort.postMessage({addr,a});
    parentPort.close();
  });
  parentPort.postMessage("ready");
`,{eval:true,workerData:{a:block,b:block,addr}});
worker.on("message",msg=>{
  if (msg==="ready") {
    assert.ok(block.check(addr));
    block.addAddress("127.0.0.2");
    worker.postMessage(block);
  } else {
    assert.deepEqual(msg.addr.toJSON(),addr.toJSON());
    assert.ok(block.check("10.255.255.255"));
    msg.a.addAddress("192.168.1.1");
    assert.ok(block.check("192.168.1.1"));
    console.log("ok");
  }
});
"#,
    )
    .unwrap();
    let out = crate::compat::trusted(Command::new(ibex_bin()))
        .current_dir(dir.path())
        .env("IBEX_GC_STRESS", "1")
        .arg(path)
        .output()
        .unwrap();
    assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
    assert_eq!(String::from_utf8_lossy(&out.stdout), "ok\n");
}

#[test]
fn destroy_from_attempt_listener_stops_fallback() {
    check_http_client(
        "net_cancel.mjs",
        r#"
import assert from "node:assert/strict";
import net from "node:net";
const server = net.createServer(()=>assert.fail("socket connected after destroy"));
server.listen(0,"127.0.0.1",()=>{
  const port = server.address().port;
  const socket = new net.Socket();
  const events = [];
  socket.on("connectionAttempt",ip=>events.push(ip));
  socket.on("connectionAttemptFailed",()=>socket.destroy());
  socket.on("close",()=>{
    assert.deepEqual(events,["::1"]);
    server.close(()=>console.log("ok"));
  });
  socket.connect({port,host:"test.invalid",autoSelectFamily:true,
    lookup(name,options,cb) {
      process.nextTick(cb,null,[{address:"::1",family:6},{address:"127.0.0.1",family:4}]);
    }
  });
});
"#,
        "ok\n",
    );
}

// @ref LLP 0019.003#5-http-server — preserve a partial response across next-tick destroy.
#[test]
fn partial_response_signals_an_interruption() {
    check_http_client(
        "net_truncate.mjs",
        r#"
import assert from "node:assert/strict";
import http from "node:http";
let count = 0;
const server = http.createServer((req,res)=>{
  res.writeHead(200,{"Content-Length":5,"Connection":"close"});
  res.write("part");
  process.nextTick(()=>res.socket.destroy());
});
server.listen(0,"127.0.0.1",function download() {
  http.get({host:"127.0.0.1",port:server.address().port}, res=>{
    let text = "", reason;
    res.setEncoding("utf8");
    res.on("data",data=>text+=data);
    res.on("error",err=>reason=err.code);
    res.on("close",()=>{
      assert.equal(text,"part");
      assert.equal(res.complete,false);
      assert.equal(res.aborted,true);
      assert.equal(reason,"ECONNRESET");
      if (++count<6) download();
      else server.close(()=>console.log("ok"));
    });
  });
});
"#,
        "ok\n",
    );
}

// @ref LLP 0019.003#5-http-server — the peer waits for the response
// before finishing its upload and half-closing the connection.
#[test]
fn server_parser_survives_early_replies_until_upload_end() {
    check_http_client(
        "parser_lifetime.cjs",
        r#"const assert = require('node:assert/strict');
const http = require('node:http');
const net = require('node:net');
const {once} = require('node:events');
const guard = setTimeout(() => { throw Error('stalled connection'); },10000);
const parsers = new WeakMap();
let freed = 0, ended = 0, closed = 0, cleared = 0;
const server = http.createServer((req,res) => {
  const parser = req.socket.parser;
  assert.equal(parser,parsers.get(req.socket));
  assert.equal(parser.incoming,req);
  req.on('aborted',() => assert.fail('complete upload aborted'));
  req.on('end',() => {
    ended++;
    assert.equal(req.complete,true);
    assert.equal(parser.incoming,req);
    assert.equal(req.trailers.ack,req.url === '/fixed' ? undefined : 'ok');
    process.nextTick(() => { assert.equal(parser.incoming,null); cleared++; });
  });
  res.end('accepted');
});
server.on('connection',socket => {
  const parser = socket.parser;
  assert.equal(parser.socket,socket);
  assert.equal(parser.incoming,null);
  parsers.set(socket,parser);
  const free = parser.free;
  parser.free = function() {
    freed++;
    assert.equal(this.socket,null);
    assert.equal(this.incoming,null);
    this.free = free;
    return free.call(this);
  };
  socket.on('close',() => { assert.equal(socket.parser,null); closed++; });
});
server.listen(0,'127.0.0.1',async () => {
  for (const fixed of [true,false]) {
    const peer = net.connect(server.address().port,'127.0.0.1');
    const done = once(peer,'close');
    let reply = '';
    const body = fixed ? 'Content-Length: 11\r\n\r\nhello' :
      'Transfer-Encoding: chunked\r\n\r\nb\r\nhello';
    peer.write('POST /'+(fixed?'fixed':'trailers')+' HTTP/1.1\r\nHost: localhost\r\n'+body);
    peer.setEncoding('latin1');
    peer.on('data',data => { reply += data; });
    await once(peer,'data');
    peer.end(fixed?' world\r\n':' world\r\n0\r\nAck: ok\r\n\r\n');
    await done;
    assert(reply.endsWith('accepted'));
  }
  server.close(() => {
    clearTimeout(guard);
    assert.deepEqual([freed,ended,closed,cleared],[2,2,2,2]);
    console.log('ok');
  });
});
"#,
        "ok\n",
    );
}

// @ref LLP 0019.003#45-worker-threads — both standalone hosts can move
// a listening server and a fresh connection without launching a thread.
#[test]
fn tcp_transfer_on_a_local_port() {
    check_http_client(
        "tcp_transfer.mjs",
        r#"
import assert from "node:assert/strict";
import net from "node:net";
import {once} from "node:events";
import {MessageChannel,receiveMessageOnPort} from "node:worker_threads";
const guard = setTimeout(() => { throw Error("transfer stalled"); }, 8000);
const host = "127.0.0.1";
const {port1,port2} = new MessageChannel();
const server = net.createServer({allowHalfOpen:true,pauseOnConnect:true,noDelay:true,
  keepAlive:true,keepAliveInitialDelay:3600,highWaterMark:8192});
const invalid = {code:"ERR_WORKER_HANDLE_NOT_TRANSFERABLE"};
assert.throws(() => port1.postMessage(server,[server]),invalid);
server.listen(0,host);
await once(server,"listening");
const address = server.address(), bytes = new ArrayBuffer(5);
assert.throws(() => structuredClone(server),{name:"DataCloneError"});
assert.throws(() => port1.postMessage({server,bytes,bad(){}},[bytes,server]),{name:"DataCloneError"});
assert.ok(server.listening);
assert.equal(bytes.byteLength,5);
port1.postMessage({server,same:server,bytes},[server,bytes]);
assert.equal(server.address(),null);
assert.equal(server.listening,false);
assert.equal(bytes.byteLength,0);

// Connect before consuming the port message. A dormant inbox owns the listener.
const client = net.connect(address.port,host);
await once(client,"connect");
const {message} = receiveMessageOnPort(port2);
const moved = message.server;
assert.equal(moved,message.same);
assert.equal(message.bytes.byteLength,5);
assert.deepEqual(moved.address(),address);
assert.ok(moved.allowHalfOpen && moved.pauseOnConnect && moved.noDelay && moved.keepAlive);
assert.equal(moved.keepAliveInitialDelay,3);
assert.equal(moved.highWaterMark,8192);
const [peer] = await once(moved,"connection");
assert.ok(peer.isPaused());
const [copy,alias] = structuredClone([peer,peer],{transfer:[peer]});
assert.equal(copy,alias);
assert.ok(copy instanceof net.Socket && copy.allowHalfOpen);
assert.equal(copy.remotePort,client.localPort);
assert.ok(peer.destroyed && !peer.writable);
assert.equal(peer._handle,null);
const writeError = await new Promise(resolve => peer.write("lost",resolve));
assert.equal(writeError.code,"ERR_STREAM_DESTROYED");
const input = once(copy,"data");
client.write("hello");
const [data] = await input;
assert.equal(data.toString(),"hello");
assert.throws(() => port1.postMessage(copy,[copy]),invalid);
const reply = once(client,"data");
copy.end("ok");
assert.equal((await reply)[0].toString(),"ok");
client.end();
await new Promise(resolve => moved.close(resolve));
port1.close();
port2.close();
clearTimeout(guard);
console.log("ok");
"#,
        "ok\n",
    );
}

// @ref LLP 0019.003#45-worker-threads — pass a listener in workerData,
// then send an accepted connection through two ports before serving it.
#[cfg(all(feature = "workers", unix))]
#[test]
fn tcp_transfer_to_an_http_worker() {
    use super::{Command, TempDir, ibex_bin};
    let dir = TempDir::new("http_worker");
    let path = dir.path().join("worker.mjs");
    std::fs::write(
        &path,
        r#"
import assert from "node:assert/strict";
import net from "node:net";
import http from "node:http";
import {once} from "node:events";
import {Worker} from "node:worker_threads";
const guard = setTimeout(() => { throw Error("worker transfer stalled"); }, 10000);
const host = "127.0.0.1";
const front = net.createServer({pauseOnConnect:true});
front.listen(0,host);
await once(front,"listening");
const port = front.address().port;
const worker = new Worker(`
  const {parentPort,workerData:front} = require("node:worker_threads");
  const assert = require("node:assert/strict");
  const http = require("node:http");
  const server = http.createServer((req,res) => res.end(req.url));
  assert.ok(front instanceof require("node:net").Server);
  front.once("connection",socket => {
    parentPort.postMessage(socket,[socket]);
    assert.ok(socket.destroyed);
    front.close();
  });
  parentPort.once("message",socket => {
    server.emit("connection",socket);
    parentPort.close();
  });
`,{eval:true,workerData:front,transferList:[front]});
assert.equal(front.listening,false);
const exit = once(worker,"exit");
worker.once("message",socket => {
  assert.ok(socket instanceof net.Socket);
  worker.postMessage(socket,[socket]);
  assert.ok(socket.destroyed);
});
const response = await new Promise((resolve,reject) => {
  http.get({host,port,path:"/moved",agent:false},resolve).on("error",reject);
});
let body = "";
response.on("data",chunk => { body += chunk; });
await once(response,"end");
assert.equal(body,"/moved");
assert.equal((await exit)[0],0);
clearTimeout(guard);
console.log("ok");
"#,
    )
    .unwrap();
    let out = crate::compat::trusted(Command::new(ibex_bin()))
        .current_dir(dir.path())
        .env("IBEX_GC_STRESS", "1")
        .arg(path)
        .output()
        .unwrap();
    assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
    assert_eq!(String::from_utf8_lossy(&out.stdout), "ok\n");
}

// @ref LLP 0019.003#5-http-server — an alarm from an earlier reply
// must never time out a later request while its handler is active.
#[test]
fn keep_alive_deadline_restarts_after_a_slow_second_response() {
    check_http_client(
        "idle_reuse.mjs",
        r#"
import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {connect} from 'node:net';
import {once} from 'node:events';
const guard = setTimeout(() => process.exit(2),8000);
let first, count = 0, sent = false;
const server = createServer({keepAliveTimeout:120,keepAliveTimeoutBuffer:0},(req,res) => {
  assert.equal(req.headers['x-pair'],'a, b');
  assert.deepEqual(req.headersDistinct['x-pair'],['a','b']);
  assert.deepEqual(req.rawHeaders.slice(-4),['X-Pair','a','x-pair','b']);
  if (++count === 1) {
    first = req.socket;
    res.end('first');
  } else {
    assert.equal(req.socket,first);
    assert.equal(req.socket.timeout,0);
    assert.equal(req.url,'/slow?x=%2F');
    setTimeout(() => { sent = true; res.end('second'); },250);
  }
});
server.on('timeout',socket => {
  assert(sent);
  assert.equal(socket,first);
  socket.destroy();
});
server.listen(0,'127.0.0.1');
await once(server,'listening');
const socket = connect(server.address().port,'127.0.0.1');
const send = url => socket.write('GET '+url+' HTTP/1.1\r\nHost: localhost\r\nX-Pair: a\r\nx-pair: b\r\n\r\n');
let wire = '', next = false;
socket.on('data',chunk => {
  wire += chunk.toString();
  if (!next && wire.includes('first')) { next = true; send('/slow?x=%2F'); }
});
send('/');
await once(socket,'close');
assert.equal(count,2);
assert(wire.endsWith('second'));
server.close();
clearTimeout(guard);
console.log('ok');
"#,
        "ok\n",
    );
}

// @ref LLP 0019.003#5-http-server — end(buffer) owns the bytes even above
// the high water mark. Check the lifecycle on a reused connection.
#[test]
fn complete_reply_snapshots_the_body_and_preserves_tick_order() {
    check_http_client(
        "complete.cjs",
        r#"const http = require('node:http');
const assert = require('node:assert/strict');
const agent = new http.Agent({keepAlive:true,maxSockets:1});
const events = [];
const server = http.createServer({highWaterMark:128},(req,res) => {
  const log = [];
  events.push(log);
  const bytes = Buffer.alloc(4096, 97);
  req.on('resume',()=>log.push('resume'));
  req.on('end',()=>log.push('end'));
  req.on('close',()=>log.push('closed'));
  res.on('drain',()=>log.push('drain'));
  res.on('finish',()=>log.push('finish'));
  res.on('close',()=>log.push('close'));
  process.nextTick(()=>log.push('before'));
  res.end(bytes,()=>log.push('callback'));
  process.nextTick(value=>log.push(value),'after');
  Promise.resolve().then(()=>log.push('promise'));
  assert.equal(res.writableLength,0);
  assert.equal(res.writableNeedDrain,false);
  assert.equal(res.writableEnded,true);
  assert.equal(res.writableFinished,false);
  bytes.fill(98);
});
server.listen(0,'127.0.0.1',async()=>{
  for(let i=0;i<2;i++)await new Promise((ok,fail)=>{
    http.get({host:'127.0.0.1',port:server.address().port,agent},res=>{
      let body = '';
      res.on('data',b=>{body+=b});
      res.on('end',()=>{assert.equal(body,'a'.repeat(4096));ok()});
    }).on('error',fail);
  });
  agent.destroy();
  const order = ['before','callback','finish','after','resume','close','end','closed','promise'];
  assert.deepEqual(events,[order,order]);
  server.close(()=>console.log('ok'));
});
"#,
        "ok\n",
    );
}

// @ref LLP 0019.003#5-http-server — Node 26.7 calls through an overridden
// read even at EOF. Unshift during resume can restore buffered data.
#[test]
fn empty_request_polls_keep_read_hooks_and_close_order() {
    check_http_client(
        "empty-lifecycle.cjs",
        r#"const http = require('node:http');
const assert = require('node:assert/strict');
const agent = new http.Agent({keepAlive:true,maxSockets:1});
let socket;
const traces = [];
const server = http.createServer((req,res)=>{
  socket ??= req.socket;
  assert.equal(req.socket,socket);
  const log = [];
  traces.push(log);
  const parser = req.socket.parser;
  const read = req.read;
  req.read = function(size) {
    log.push('read'+(size??''));
    return read.apply(this,arguments);
  };
  req.on('resume',()=>{
    log.push('resume');
    if(req.url==='/unshift'){
      req.unshift(Buffer.from('x'));
      const b=req.read(1);
      log.push('unshift:'+b);
    }
  });
  req.on('end',()=>{
    log.push('end');
    assert.equal(req.signal.aborted,false);
    assert.equal(req.destroyed,false);
    assert.equal(parser.incoming,req);
    process.nextTick(()=>{
      log.push('destroyed:'+req.destroyed+' closed:'+req.closed);
      assert.equal(parser.incoming,null);
      process.nextTick(()=>log.push('closed:'+req.closed));
    });
  });
  req.on('close',()=>{
    log.push('close:'+req.listenerCount('end'));
    assert.equal(req.closed,true);
    assert.equal(req.signal.aborted,false);
  });
  res.on('finish',()=>log.push('finish'));
  res.on('close',()=>log.push('reply'));
  if(req.url==='/custom'){
    req._destroy=(e,cb)=>{log.push('custom');cb(e)};
  }
  if(req.url==='/read')req.resume();
  res.end('ok');
});
server.listen(0,'127.0.0.1',async()=>{
  for(const path of ['/','/unshift','/custom','/read'])await new Promise((ok,fail)=>{
    http.get({host:'127.0.0.1',port:server.address().port,agent,path},res=>{
      res.resume();res.once('end',ok);
    }).on('error',fail);
  });
  agent.destroy();
  const reads = ['finish','read','read0','resume'];
  const tail = ['read','read0','reply','end'];
  const closed = ['destroyed:true closed:false','closed:true','close:2'];
  assert.deepEqual(traces,[
    [...reads,...tail,...closed],
    [...reads,'read1','unshift:x',...tail,...closed],
    [...reads,...tail,'custom','destroyed:true closed:true','close:2','closed:true'],
    ['read0','resume','read','read0','finish','read','end','reply',...closed],
  ]);
  server.close(()=>console.log('ok'));
});
"#,
        "ok\n",
    );
}

// @ref LLP 0019.003#5-http-server — framing and fields belong to one reply.
#[test]
fn pooled_response_fields_do_not_leak_across_custom_replies() {
    check_http_client(
        "field-order.cjs",
        r#"'use strict';
const http = require('node:http');
const assert = require('node:assert/strict');
const agent = new http.Agent({keepAlive:true,maxSockets:1});
let socket;
const log = [];
class Reply extends http.ServerResponse {
  constructor(req,options) {
    super(req,options);
    assert(!this.writableFinished && !this.writableEnded && !this.writableNeedDrain);
  }
}
const server = http.createServer({ServerResponse:Reply},(req,res)=>{
  socket ??= req.socket;
  assert.equal(req.socket,socket);
  assert(res instanceof Reply);
  assert(!req.destroyed && !req.closed && !res.destroyed && !res.closed);
  if(req.url==='/one'){
    res.setHeader('X-Letter',['a','b']);
    res.setHeader('Content-Length','2');
    res.setHeader('x-Skip',[]);
    res.sendDate=false;
  } else if(req.url==='/two'){
    res.setHeader('X-Letter','c');
    res.removeHeader('X-Letter');
    res.removeHeader('Content-Length');
  }
  res.end('ok');
});
server.listen(0,'127.0.0.1',async()=>{
  for(const path of ['/one','/two','/three'])await new Promise((resolve,reject)=>{
    http.get({agent,host:'127.0.0.1',port:server.address().port,path},res=>{
      let text='';
      res.on('data',b=>{text+=b});
      res.on('end',()=>{
        const h=res.headers;
        log.push([text,h['x-letter']||'',h['content-length']||'',h['transfer-encoding']||'',!!h.date,'x-skip' in h]);
        resolve();
      });
    }).on('error',reject);
  });
  agent.destroy();
  server.close(()=>console.log(JSON.stringify(log)));
});
"#,
        concat!(
            r#"[["ok","a, b","2","",false,false],["ok","","","chunked",true,false],"#,
            r#"["ok","","2","",true,false]]"#,
            "\n"
        ),
    );
}

// @ref LLP 0019.003#5-http-server — compare both message types with Node 26.7.
#[test]
fn inherited_field_names_keep_distinct_and_raw_views() {
    let view = r#"[[["a",true,true,true],null,["c, d",true,true,true]],"b",["b"],["c","d"]]"#;
    check_http_client(
        "names.cjs",
        r#"'use strict';
const http = require('node:http');
const assert = require('node:assert/strict');
function view(msg) {
  const h = msg.headers;
  assert.equal(Object.getPrototypeOf(h), Object.prototype);
  const properties = ['constructor','__proto__','x-tag'].map(name=>{
    const d = Object.getOwnPropertyDescriptor(h,name);
    return d && [d.value,d.enumerable,d.writable,d.configurable];
  });
  const i = msg.rawHeaders.indexOf('__proto__');
  assert(i>=0);
  return [properties,msg.rawHeaders[i+1],msg.headersDistinct['__proto__'],msg.headersDistinct['x-tag']];
}
function fields(msg) {
  msg.setHeader('Constructor','a');
  msg.setHeader('__proto__','b');
  msg.setHeader('x-tag',['c','d']);
}
let request;
const server = http.createServer((req,res)=>{
  request = view(req);
  fields(res);
  res.end('ok');
});
server.listen(0,'127.0.0.1',()=>{
  const req=http.request({host:'127.0.0.1',port:server.address().port},res=>{
    console.log(JSON.stringify([request,view(res)]));
    res.resume();
    res.on('end',()=>server.close());
  });
  fields(req);
  req.end();
});
"#,
        &format!("[{view},{view}]\n"),
    );
}
