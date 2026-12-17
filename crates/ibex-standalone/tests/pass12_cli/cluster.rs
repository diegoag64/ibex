//! @ref LLP 0019.003#44-child-processes — launch the real executable.
//! Require a result from the children as well as a successful parent exit.
use super::{Command, TempDir, ibex_bin};

fn run(name: &str, source: &str, expected: &str) {
    let dir = TempDir::new("cluster");
    std::fs::write(dir.path().join(name), source).unwrap();
    let output = crate::compat::trusted(Command::new(ibex_bin()))
        .current_dir(dir.path())
        .env("NODE_CLUSTER_SCHED_POLICY", "rr")
        .arg(name)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
    assert_eq!(String::from_utf8_lossy(&output.stdout), expected);
}

#[cfg(feature = "net")]
#[test]
fn unix_child_stdio_duplex_writes_and_half_close() {
    run(
        "duplex.cjs",
        r#"const assert = require('node:assert/strict');
const {spawn} = require('node:child_process');
const {Socket} = require('node:net');
const {Duplex} = require('node:stream');
const timer = setTimeout(() => process.exit(7), 10000);
// Block on stderr before reading stdout or stdin. The parent must drive
// all three writes independently and still receive bytes after end().
const child = spawn('sh',['-c','cat <&2 >&2 && printf B >&2 && cat <&1 && printf A && cat']);
assert.equal(child.stdio[1],child.stdout);
assert.equal(child.stdio[2],child.stderr);
const data = [[],[],[]];
let completed = 0;
for (const [fd,stream] of child.stdio.entries()) {
  assert(stream instanceof Socket);
  assert(stream instanceof Duplex);
  assert.equal(stream.readable, fd !== 0);
  assert.equal(stream.writable,true);
  assert.equal(stream.pending,false);
  assert.equal(stream.readyState,fd ? 'open' : 'writeOnly');
  assert.equal(stream.unref()._handle.hasRef(),false);
  assert.equal(stream.ref()._handle.hasRef(),true);
  if (fd) stream.on('data', b => data[fd].push(b));
  assert.equal(stream.write(Buffer.alloc(512*1024,97+fd),err=>{assert.ifError(err);completed++}),false);
  stream.end();
}
child.on('close',(code,signal)=>{
  assert.equal(code,0);
  assert.equal(signal,null);
  assert.equal(completed,3);
  assert.equal(Buffer.concat(data[1]).toString(),'b'.repeat(512*1024)+'A'+'a'.repeat(512*1024));
  assert.equal(Buffer.concat(data[2]).toString(),'c'.repeat(512*1024)+'B');
  clearTimeout(timer);
  console.log("duplex ok");
});
"#,
        "duplex ok\n",
    );
}

#[cfg(feature = "net")]
#[test]
fn child_auto_close_runs_the_stdin_destroy_hook_after_exit_status_is_set() {
    run(
        "cleanup.cjs",
        r#"const assert = require('node:assert/strict');
const child = require('node:child_process').spawn('sh',['-c','exit 3']);
const {stdin} = child;
const original = stdin._destroy;
let cleanups = 0;
stdin._destroy = function(err, done) {
  assert.equal(this, stdin);
  assert.equal(child.exitCode, 3);
  assert.equal(err, null);
  setImmediate(() => {
    cleanups++;
    original.call(this, err, done);
  });
};
child.on('close', code => {
  assert.equal(cleanups, 1);
  assert.equal(code, 3);
  console.log('clean');
});"#,
        "clean\n",
    );
}

#[test]
fn advanced_fork_preserves_graphs_and_large_views() {
    run(
        "graph.cjs",
        r#"
'use strict';
const assert = require('node:assert/strict');
const {fork,spawn} = require('node:child_process');
const fs = require('node:fs');
const v8 = require('node:v8');
if (process.argv[2] === 'child') {
  assert.equal(process.channel.fd, 4);
  assert.equal(process.env.NODE_CHANNEL_SERIALIZATION_MODE, undefined);
  process.on('message', msg => process.send(msg));
} else {
  for (const serialization of [null,42,'other'])
    assert.throws(() => spawn(process.execPath,[],{serialization}), {code:'ERR_INVALID_ARG_VALUE'});
  const child = fork(__filename,['child'],{
    stdio:['ignore','inherit','inherit','ignore','ipc'], serialization:'advanced',
  });
  const fd = child.channel.fd;
  assert.ok(fs.fstatSync(fd).isSocket());
  assert.throws(()=>child.send({fn(){}}),/could not be cloned/);
  const original = Buffer.alloc(1024*1024+2,10);
  const bytes = original.subarray(1,original.length-1);
  const key = {x:1};
  const packet = {key, bytes, data:new Map(), value:1234567890123456789n,
                  view:new Float64Array([Math.PI,-0,NaN]), other:new DataView(bytes.buffer,1,4)};
  packet.data.set(key,new Set([packet]));
  let received = 0, sent = 0;
  child.on('message', message => {
    if (++received === 1) {
      assert.equal(message,42);
      return;
    }
    if (received === 2) {
      assert.ok(message.data.get(message.key).has(message));
      assert.equal(message.value,packet.value);
      assert.deepEqual(message.view,packet.view);
      assert.equal(message.other.getUint32(0),0x0a0a0a0a);
      assert.ok(Buffer.isBuffer(message.bytes));
      assert.equal(message.bytes.length,bytes.length);
      assert(message.bytes.equals(Buffer.alloc(bytes.length,10)));
      return;
    }
    assert.equal(message,'end');
    child.disconnect();
  });
  child.on('close', code => {
    assert.equal(code,0);
    assert.equal(sent,2);
    assert.equal(received,3);
    assert.throws(()=>fs.fstatSync(fd),{code:'EBADF'});
    console.log('drained');
  });
  // Hand-craft the first record independently of the IPC writer.
  const data = v8.serialize(42), prefix = Buffer.alloc(4);
  prefix.writeUInt32BE(data.length);
  for (const byte of prefix) fs.writeSync(fd,Buffer.from([byte]));
  fs.writeSync(fd,data);
  const done = err => { assert.ifError(err); sent++; };
  child.send(packet,done);
  bytes.fill(99);
  child.send('end',done);
}
"#,
        "drained\n",
    );
}

#[cfg(feature = "workers")]
#[test]
fn advanced_ipc_copies_port_properties_without_transferring_ownership() {
    run(
        "ports.cjs",
        r#"
'use strict';
const assert = require('node:assert/strict');
if (process.argv[2] === 'child') {
  process.once('message', ({ports,views})=>{
    assert.equal(ports[0],ports[1]);
    assert.deepEqual(ports[0],{visible:'data'});
    assert(Buffer.isBuffer(views[0]));
    assert(!Buffer.isBuffer(views[1]));
    process.send(ports);
  });
} else {
  const {port1,port2}=new (require('node:worker_threads').MessageChannel)();
  const child = require('node:child_process').fork(__filename,['child'],{serialization:'advanced'});
  port1.visible = 'data';
  port1.addEventListener('message',()=>{});
  port1.unref();
  const first = new Uint8Array([10]), second = Buffer.from('text');
  Object.defineProperty(first,'constructor',{value:Buffer});
  Object.defineProperty(second,'constructor',{value:Uint8Array});
  child.once('message', ports => {
    assert.equal(ports[0],ports[1]);
    port2.once('message', value=>{
      assert.equal(value,'data');
      port1.close();
      port2.close();
      console.log('retained');
    });
    port1.postMessage(ports[0].visible);
  });
  child.send({ports:[port1,port1],views:[first,second]});
}
"#,
        "retained\n",
    );
}

#[test]
fn json_order_and_disconnect() {
    run(
        "pipe.cjs",
        r#"
const cluster=require("node:cluster"),assert=require("node:assert/strict");
if (cluster.isPrimary) {
  cluster.setupPrimary({silent:true,args:["run"]});
  const worker=cluster.fork({TOKEN:"parent"});
  const order=[];
  let text="";
  worker.process.stdout.setEncoding("utf8");
  worker.process.stdout.on("data",buf=>text+=buf);
  worker.on("online",()=>{order.push("online");worker.send({input:"z".repeat(384*1024)});worker.send({end:42})});
  cluster.on("message",(w,msg)=>{
    assert.equal(w,worker);
    assert.equal(msg.reply.length,384*1024);
    assert.equal(msg.end,42);
    order.push("message");
    worker.disconnect();
  });
  worker.on("disconnect",()=>order.push("disconnect"));
  worker.process.on("close",(code,signal)=>{
    assert.equal(code,0);
    assert.equal(signal,null);
    assert.deepEqual(order,["online","message","disconnect"]);
    assert.equal(text.trim(),"run parent");
    console.log("done");
  });
} else {
  console.log(process.argv[2],process.env.TOKEN);
  let reply;
  cluster.worker.on("message",msg=>{
    if (msg.input) reply=msg.input;
    else cluster.worker.send({reply,end:msg.end});
  });
}
"#,
        "done\n",
    );
}

// @ref LLP 0019.003#44-child-processes — let the process watcher
// observe exit while the reader is awaiting its first acknowledgement.
#[cfg(feature = "workers")]
#[test]
fn cluster_exit_preserves_the_last_messages_of_a_closed_peer() {
    for mode in ["json", "advanced"] {
        let app = r#"
const assert = require("node:assert/strict");
const cluster = require("node:cluster");
if (cluster.isWorker) {
  for (let i=0; i<32; i++) process.send(i);
  process.exit(42);
} else {
  cluster.setupPrimary({serialization:"MODE"});
  const worker = cluster.fork();
  let received = 0;
  worker.on("message", n=>{
    assert.equal(n,received++);
    if (n === 0) Atomics.wait(new Int32Array(new SharedArrayBuffer(4)),0,0,75);
  });
  worker.once("exit",(code,signal)=>{
    assert.equal(code,42);
    assert.equal(signal,null);
    assert.equal(received,32);
    console.log("drained");
  });
}
"#;
        run("drain.cjs", &app.replace("MODE", mode), "drained\n");
    }
}

#[cfg(feature = "net")]
#[test]
fn round_robin_preserves_client_address_and_request_body() {
    let app = r#"
import assert from "node:assert/strict";
import cluster,{isPrimary,Worker} from "node:cluster";
import http from "node:http";
if (isPrimary) {
  cluster.setupPrimary({serialization:'MODE'});
  const ports=[], seen=new Set();
  let exits=0;
  cluster.on("exit",(w,code,signal)=>{
    assert.equal(code,0);
    assert.equal(signal,null);
    assert.equal(w.exitedAfterDisconnect,true);
    if (++exits===2) console.log("drained");
  });
  cluster.on("listening",async (worker,addr)=>{
    assert.ok(worker instanceof Worker);
    assert.equal(cluster.workers[worker.id],worker);
    ports.push(addr.port);
    if (ports.length<2) return;
    assert.equal(ports[0],ports[1]);
    function post(i) {
      return new Promise((resolve,reject)=>{
        const req=http.request({agent:false,method:"POST",host:"127.0.0.1",port:addr.port,path:"/add"},res=>{
          let text="";
          res.setEncoding("utf8");
          res.on("data",part=>text+=part);
          res.on("end",()=>{
            const answer=JSON.parse(text);
            assert.equal(answer.n,i+1);
            assert.equal(answer.peer,req.socket.localPort);
            assert.equal(answer.tag,"worker-"+answer.id);
            seen.add(answer.id);
            resolve();
          });
        });
        req.on("error",reject);
        req.setHeader("Content-Type","application/json");
        req.end(JSON.stringify({n:i}));
      });
    }
    for(let i=0;i<8;i++) await post(i);
    await Promise.all(Array.from({length:24},(_,i)=>post(i)));
    assert.deepEqual([...seen].sort(),[1,2]);
    console.log("served");
    cluster.disconnect();
  });
  for(let i=1;i<=2;i++) cluster.fork({TAG:"worker-"+i});
} else {
  assert.ok(cluster.isWorker);
  assert.equal(process.env.NODE_UNIQUE_ID,undefined);
  const id=cluster.worker.id;
  const tag=process.env.TAG;
  http.createServer((req,res)=>{
    let text="";
    req.on("data",part=>text+=part);
    req.on("end",()=>{
      const n=JSON.parse(text).n+1;
      res.end(JSON.stringify({id,tag,n,peer:req.socket.remotePort}));
    });
  }).listen(0,"127.0.0.1");
}
"#;
    for mode in ["json", "advanced"] {
        let source = app.replace("MODE", mode);
        run("http.mjs", &source, "served\ndrained\n");
    }
}

#[cfg(feature = "net")]
#[test]
fn shared_kernel_listener() {
    run(
        "shared.cjs",
        r#"
const assert=require("node:assert/strict");
const cluster=require("cluster"), net=require("net");
if (cluster.isPrimary) {
  cluster.schedulingPolicy=cluster.SCHED_NONE;
  const ports=[], replies=new Set();
  cluster.on("listening",(w,addr)=>{
    ports.push(addr.port);
    if (ports.length===1) return;
    assert.equal(ports[0],addr.port);
    function check(count) {
      const socket=net.connect(addr.port,"127.0.0.1");
      let body="";
      socket.on("data",chunk=>body+=chunk);
      socket.on("end",()=>{
        assert.equal(body,"echo:"+count);
        replies.add(body);
        if (count===8) {
          cluster.disconnect(()=>console.log("replies",replies.size));
        } else check(count+1);
      });
      socket.write(String(count));
    }
    check(1);
  });
  cluster.fork();
  cluster.fork();
} else {
  net.createServer(socket=>socket.once("data",b=>socket.end("echo:"+b))).listen(0,"127.0.0.1");
}
"#,
        "replies 8\n",
    );
}

#[cfg(feature = "net")]
#[test]
fn abort_and_relisten_inside_worker_listening_callback() {
    run(
        "restart.cjs",
        r#"
const cluster = require("node:cluster"), http = require("node:http");
const assert = require("node:assert/strict");
const guard = setTimeout(() => { throw Error("restart timeout"); }, 8000);
if (cluster.isPrimary) {
  const worker = cluster.fork();
  let ready = 0;
  worker.on("listening", () => ready++);
  worker.on("exit", code => {
    assert.equal(code, 0);
    console.log("restarted",ready);
    clearTimeout(guard);
  });
} else {
  const server = http.createServer();
  let binds = 0;
  function start() {
    const ac = new AbortController();
    server.once("close", () => {
      if (++binds < 2) return start();
      clearTimeout(guard);
      process.disconnect();
    });
    server.listen({port:0,host:"127.0.0.1",signal:ac.signal,backlog:32}, () => ac.abort());
  }
  start();
}
"#,
        "restarted 0\n",
    );
}

#[cfg(feature = "net")]
#[test]
fn full_workers_yield_connections() {
    run(
        "capacity.cjs",
        r#"
const cluster=require("node:cluster");
const net=require("node:net");
const assert=require("node:assert/strict");
if (cluster.isPrimary) {
  cluster.schedulingPolicy=cluster.SCHED_RR;
  const clients=[], owners=[];
  let listening=0,exits=0;
  cluster.on("listening",(worker,{port})=>{
    if (++listening!==3) return;
    for (let i=0;i<4;i++) {
      const c=net.connect(port,"127.0.0.1");
      clients.push(c);
      c.once("data",data=>{
        owners.push(String(data));
        if (owners.length===4) {
          assert.deepEqual(owners.sort(),["2","3","3","3"]);
          for (const client of clients) client.end();
          cluster.disconnect();
        }
      });
    }
  });
  cluster.on("exit",(w,code)=>{
    assert.equal(code,0);
    if (++exits===3) console.log("limited");
  });
  for (const max of [0,1,3]) cluster.fork({LIMIT:max});
} else {
  const s=net.createServer(socket=>socket.write(String(cluster.worker.id)));
  s.maxConnections=Number(process.env.LIMIT);
  s.listen(0,"127.0.0.1");
}
"#,
        "limited\n",
    );
}

#[cfg(feature = "net")]
#[test]
fn socket_to_http_restores_prefix_and_original_socket() {
    run(
        "sendapp.cjs",
        r#"
const assert = require("node:assert/strict");
const http = require("node:http"), net = require("node:net");
if (process.argv[2] === "worker") {
  let original;
  const server = http.createServer((req,res) => {
    assert.equal(req.socket,original);
    assert.equal(req.socket.remoteAddress,"127.0.0.1");
    assert.equal(req.method,"POST");
    assert.equal(req.url,"/orders?q=2");
    assert.equal(server.listening,false);
    let body = "";
    req.on("data", chunk => body += chunk);
    req.on("end", () => res.end("got " + body));
  });
  server.on("connection", socket => {
    assert.equal(socket.server,server);
    assert.equal(socket,original);
  });
  process.on("message",(msg,socket) => {
    assert.ok(socket instanceof net.Socket);
    original = socket;
    if (msg.head) socket.unshift(Buffer.from(msg.head));
    assert.ok(server.emit("connection",socket));
    socket.resume();
  });
} else {
  const child = require("node:child_process").fork(__filename,["worker"]);
  child.on("exit",code => { assert.equal(code,0); console.log("drained"); });
  const head = "PO";
  const front = net.createServer({pauseOnConnect:true}, socket => {
    child.send({head},socket);
  });
  front.listen(0,"127.0.0.1", () => {
    const client = net.connect(front.address().port,"127.0.0.1", () => {
      client.write("POST".slice(head.length)+" /orders?q=2 HTTP/1.1\r\nHost: 127.0.0.1:"+front.address().port+"\r\nContent-Length: 6\r\nConnection: close\r\n\r\ncoffee");
    });
    let reply = "";
    client.on("data",data => reply += data);
    client.on("end", () => {
      assert.match(reply,/^HTTP\/1\.1 200 /);
      assert.ok(reply.endsWith("got coffee"),reply);
      console.log("OK");
      front.close(()=>child.disconnect());
    });
  });
}
"#,
        "OK\ndrained\n",
    );
}

#[cfg(feature = "net")]
#[test]
fn http_router_forwards_a_shared_upload_and_transfers_an_upgrade() {
    run(
        "http_route.cjs",
        r#"
const assert = require("node:assert/strict");
const http = require("node:http"), net = require("node:net");
const payload = Buffer.alloc(196627);
for (let i=0;i<payload.length;i++) payload[i] = i % 251;
setTimeout(()=>process.exit(71),10000).unref();
if (process.argv[2] === "worker") {
  let active;
  const server = http.createServer((req,res)=>{
    assert.equal(req.socket,active);
    assert.equal(req.url,"/upload");
    const chunks = [];
    req.on("data",b=>chunks.push(b));
    req.on("end",()=>{
      assert.deepEqual(Buffer.concat(chunks),payload);
      res.end("received");
    });
    process.send("body");
  });
  server.on("upgrade",(req,socket,head)=>{
    assert.equal(socket,active);
    assert.equal(head.toString(),"prefix");
    socket.once("data",b=>socket.end("echo:"+b));
    socket.write("ready");
  });
  process.on("message",(bytes,socket)=>{
    if (socket) {
      active = socket;
      server.emit("connection",socket);
    }
    active.emit("data",bytes);
    active.resume();
  });
} else {
  const child = require("node:child_process").fork(__filename,["worker"],{serialization:"advanced"});
  const front = http.createServer(req=>req.resume());
  const head = "GET /chat HTTP/1.1\r\nHost: localhost\r\nConnection: Upgrade\r\nUpgrade: chat\r\n\r\nprefix";
  let keep = true;
  front.on("connection",socket=>{
    let sent = false;
    socket.on("data",b=>{
      if (!sent) {
        sent = true;
        child.send(b,socket,{keepOpen:keep});
      } else child.send(b);
    });
  });
  front.listen(0,"127.0.0.1",()=>{
    const dial = () => net.connect(front.address().port,"127.0.0.1");
    const upload = dial();
    child.once("message",msg=>{
      assert.equal(msg,"body");
      upload.write(payload);
    });
    upload.write("POST /upload HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nContent-Length: "+payload.length+"\r\n\r\n");
    let ack = "";
    upload.on("data",b=>ack+=b);
    upload.on("end",()=>{
      assert.ok(ack.endsWith("received"),ack);
      keep = false;
      const chat = dial();
      chat.write(head);
      let data = "";
      chat.on("data",b=>{data+=b;if(data==="ready")chat.write("ping")});
      chat.on("end",()=>{
        assert.equal(data,"readyecho:ping");
        console.log("echo");
        front.close(()=>child.disconnect());
      });
    });
  });
  child.on("exit",code=>{assert.equal(code,0);console.log("drained")});
}
"#,
        "echo\ndrained\n",
    );
}

#[cfg(feature = "net")]
#[test]
fn interrupted_shared_upload_releases_the_recipient() {
    run(
        "http_abort.cjs",
        r#"
const assert = require("node:assert/strict");
const http = require("node:http"), net = require("node:net");
setTimeout(()=>process.exit(74),10000).unref();
if (process.argv[2] === "worker") {
  const server = http.createServer(req=>{
    let aborted = false;
    req.on("aborted",()=>{aborted = true});
    req.on("error",()=>{});
    req.socket.on("close",()=>{
      assert.ok(aborted);
      process.send("done");
    });
    req.resume();
    process.send("body");
  });
  process.on("message",(head,socket)=>{
    server.emit("connection",socket);
    socket.emit("data",Buffer.from(head));
    socket.resume();
  });
} else {
  const child = require("node:child_process").fork(__filename,["worker"]);
  const front = http.createServer(req=>{req.on("error",()=>{});req.resume()});
  front.on("connection",s=>s.once("data",b=>child.send(b.toString(),s,{keepOpen:true})));
  front.listen(0,"127.0.0.1",()=>{
    const socket = net.connect(front.address().port,"127.0.0.1");
    child.on("message",m=>{
      if (m==="body") socket.destroy();
      else front.close(()=>child.disconnect());
    });
    socket.write("POST / HTTP/1.1\r\nHost: localhost\r\nContent-Length: 65000\r\n\r\nabc");
  });
  child.on("exit",code=>{assert.equal(code,0);console.log("aborted")});
}
"#,
        "aborted\n",
    );
}

#[cfg(feature = "net")]
#[test]
fn listener_survives_parent_close() {
    run(
        "listenerapp.cjs",
        r#"
const assert = require("node:assert/strict");
const net = require("node:net");
if (process.argv[2] === "worker") {
  process.on("message",(message,server) => {
    assert.ok(server instanceof net.Server);
    assert.equal(server.address().port,message.port);
    server.on("connection",socket => {
      socket.end("worker");
      server.close();
    });
    process.send("ready");
  });
} else {
  const child = require("node:child_process").fork(__filename,["worker"]);
  const front = net.createServer(() => assert.fail("parent accepted"));
  front.listen(0,"127.0.0.1", () => {
    const {port} = front.address();
    child.send({port},front);
    child.on("message", msg => {
      assert.equal(msg,"ready");
      front.close(() => {
        const client = net.connect(port,"127.0.0.1");
        let text = "";
        client.on("data",chunk => text += chunk);
        client.on("end", () => {
          assert.equal(text,"worker");
          child.disconnect();
        });
      });
    });
  });
  child.on("exit",code => { assert.equal(code,0); console.log("shared"); });
}
"#,
        "shared\n",
    );
}

#[cfg(feature = "net")]
#[test]
fn close_waits_for_remote_sockets_after_ordered_sends() {
    run(
        "countapp.cjs",
        r#"
const assert = require("node:assert/strict");
const net = require("node:net");
if (process.argv[2] === "worker") {
  const open = [];
  process.on("message",(msg,socket) => {
    if (msg === "done") {
      assert.equal(open.length,3);
      for (const s of open) s.end("bye");
    } else if (msg === "count") {
      assert.equal(open.length,3);
      process.send("count");
    } else {
      assert.equal(msg,open.length);
      open.push(socket);
    }
  });
} else {
  const child = require("node:child_process").fork(__filename,["worker"]);
  let accepted = 0, done = 0;
  process.on("exit", () => assert.equal(done,3));
  const front = net.createServer({pauseOnConnect:true}, socket => {
    child.send(accepted++,socket);
    if (accepted === 3) child.send("count");
  });
  child.on("message", () => {
    front.getConnections((err,n) => {
      assert.ifError(err);
      assert.equal(n,3);
      front.close(()=>child.disconnect());
      child.send("done");
    });
  });
  front.listen(0,"127.0.0.1", () => {
    for (let i=0;i<3;i++) {
      const client = net.connect(front.address().port,"127.0.0.1");
      let reply = "";
      client.on("data",data => reply += data);
      client.on("end", () => {
        assert.equal(reply,"bye");
        done++;
      });
    }
  });
  child.on("exit",code => { assert.equal(code,0); console.log("drained"); });
}
"#,
        "drained\n",
    );
}

#[cfg(feature = "net")]
#[test]
fn inherited_listener_and_connected_stream_outlive_the_parent_handles() {
    run(
        "inherited.cjs",
        r#"
const assert = require("node:assert/strict");
const {spawn} = require("node:child_process");
const {once} = require("node:events");
const net = require("node:net");
const http = require("node:http");
const fs = require("node:fs");
const fd = 5;
const guard = setTimeout(() => process.exit(9), 10000);
function released() {
  assert.throws(() => fs.fstatSync(fd), {code:"EBADF"});
  clearTimeout(guard);
  process.disconnect();
}
if (process.argv[2] === "http") {
  const server = http.createServer((req,res) => res.end(req.method + req.url));
  server.listen({fd}, () => {
    assert.deepEqual(server.address(), JSON.parse(process.argv[3]));
    assert.ok(fs.fstatSync(fd).isSocket());
    process.send("ready");
  });
  process.once("message", () => server.close(released));
} else if (process.argv[2] === "tcp") {
  const socket = new net.Socket({fd});
  assert.equal(socket.remoteAddress, "127.0.0.1");
  assert.equal(socket.localPort, +process.argv[3]);
  assert.ok(fs.fstatSync(fd).isSocket());
  socket.on("connect", () => assert.fail("already connected"));
  socket.on("close", released);
  socket.pipe(socket);
  process.send("ready");
} else (async () => {
  const host = "127.0.0.1";
  for (const mode of ["http","tcp"]) {
    const front = net.createServer({pauseOnConnect:true});
    front.listen(0,host);
    await once(front,"listening");
    const address = front.address();
    const {port} = address;
    const client = mode === "tcp" && net.connect(port,host);
    const socket = client && (await once(front,"connection"))[0];
    const child = spawn(process.execPath,["--allow-all",__filename,mode,JSON.stringify(client ? port : address)],{
      stdio:["ignore","inherit","inherit","ipc","ignore",socket || front._handle],
    });
    const exit = once(child,"close");
    front.close();
    if (socket) socket.destroy();
    const [message] = await once(child,"message");
    assert.equal(message,"ready");
    if (client) {
      const chunks = [];
      client.on("data",c => chunks.push(c));
      const bytes = Buffer.alloc(131073,0x93);
      client.end(bytes);
      await once(client,"end");
      assert.ok(Buffer.concat(chunks).equals(bytes));
    } else {
      const [res] = await once(http.get({host,port,path:"/check",agent:false}),"response");
      assert.equal(res.statusCode,200);
      let text = "";
      res.on("data",chunk => text+=chunk);
      await once(res,"end");
      assert.equal(text,"GET/check");
      child.send("stop");
    }
    assert.deepEqual(await exit,[0,null]);
  }
  clearTimeout(guard);
  console.log("inherited");
})().catch(e => {console.error(e);process.exit(1)});
"#,
        "inherited\n",
    );
}

#[cfg(feature = "net")]
#[test]
fn invalid_listen_descriptors_fail_asynchronously_and_leave_files_open() {
    run(
        "badfd.cjs",
        r#"
const assert = require("node:assert/strict");
const fs = require("node:fs");
const net = require("node:net");
const file = fs.openSync(__filename,"r");
let pending = 0;
let synchronous = true;
for (const fd of [file, 0x7fffffff, file + 0.5]) {
  const server = net.createServer();
  pending++;
  assert.equal(server.listen({fd}),server);
  server.once("listening", () => assert.fail("unexpected listener"));
  server.once("error", err => {
    assert.equal(synchronous,false);
    assert.equal(err.code,"EINVAL");
    assert.equal(err.syscall,"listen");
    assert.equal(err.address,null);
    assert.equal(server.listening,false);
    if (!--pending) {
      assert.ok(fs.fstatSync(file).isFile());
      fs.closeSync(file);
      console.log("rejected");
    }
  });
}
synchronous = false;
"#,
        "rejected\n",
    );
}

#[cfg(feature = "net")]
#[test]
fn spawn_redirects_version_to_live_socket() {
    run(
        "socketstdio.cjs",
        r#"
const assert = require("node:assert/strict");
const {spawn} = require("node:child_process");
const net = require("node:net");
const server = net.createServer(socket => {
  spawn(process.execPath, ["-v"], {stdio:["ignore",socket,"inherit"]})
    .on("close", code => { assert.equal(code,0); socket.end(); });
});
server.listen(0,"127.0.0.1", () => {
  const client = net.connect(server.address().port,"127.0.0.1");
  let version = "";
  client.on("data",chunk => version += chunk);
  client.on("end", () => {
    assert.equal(version.trim(),process.version);
    server.close(() => console.log("version"));
  });
});
"#,
        "version\n",
    );
}

#[cfg(feature = "net")]
#[test]
fn last_socket_and_worker_can_close_together() {
    run(
        "last.cjs",
        r#"
const assert = require("node:assert/strict");
const net = require("node:net");
if (process.argv[2] === "worker") {
  process.once("message", (_,socket) => socket.end("echo"));
  process.send("ready");
} else {
  const child = require("node:child_process").fork(__filename,["worker"]);
  let exited = false, closed = false;
  child.on("exit", code => { assert.equal(code,0); exited = true; });
  child.once("message", () => {
    const server = net.createServer(socket => child.send("socket",socket));
    server.listen(0,"127.0.0.1", () => {
      const client = net.connect(server.address().port,"127.0.0.1");
      let reply = "";
      client.on("data",chunk => reply += chunk);
      client.on("close", () => {
        assert.equal(reply,"echo");
        server.close(() => { closed = true; });
      });
    });
  });
  process.on("exit", () => { assert.ok(exited && closed); console.log("done"); });
}
"#,
        "done\n",
    );
}
