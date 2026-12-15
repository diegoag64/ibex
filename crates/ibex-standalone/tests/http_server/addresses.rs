//! @ref LLP 0019.003#51-duplex-tcp — use real loopback sockets and
//! deterministic lookups in both source and packaged applications.
use super::check_http_client;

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
    let out = Command::new(ibex_bin())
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
