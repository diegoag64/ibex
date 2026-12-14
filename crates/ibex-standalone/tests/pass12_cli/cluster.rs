//! @ref LLP 0019.003#44-child-processes — launch the real executable.
//! Require a result from the children as well as a successful parent exit.
use super::{Command, TempDir, ibex_bin};

fn run(name: &str, source: &str, expected: &str) {
    let dir = TempDir::new("cluster");
    std::fs::write(dir.path().join(name), source).unwrap();
    let output = Command::new(ibex_bin())
        .current_dir(dir.path())
        .env("NODE_CLUSTER_SCHED_POLICY", "rr")
        .arg(name)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
    assert_eq!(String::from_utf8_lossy(&output.stdout), expected);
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

#[cfg(feature = "net")]
#[test]
fn round_robin_preserves_client_address_and_request_body() {
    run(
        "http.mjs",
        r#"
import assert from "node:assert/strict";
import cluster,{isPrimary,Worker} from "node:cluster";
import http from "node:http";
if (isPrimary) {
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
"#,
        "served\ndrained\n",
    );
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
