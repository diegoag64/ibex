//! @ref LLP 0019.003#51-duplex-tcp — UDP packets cross the VM boundary
//! intact. Run in source and packaged mode with moving collection.
use super::{TempDir, check_node_entry};

#[test]
fn datagram_boundaries_and_replies() {
    let dir = TempDir::new("datagrams");
    let entry = dir.path().join("exchange.mjs");
    std::fs::write(
        &entry,
        r#"import dgram, {Socket, createSocket} from 'node:dgram';
import {once} from 'node:events';
import assert from 'node:assert/strict';
import {AsyncLocalStorage} from 'node:async_hooks';
const guard = setTimeout(()=>process.exit(2),60000);
assert.equal(createSocket,dgram.createSocket);
const context = new AsyncLocalStorage();
const server = context.run('server',()=>createSocket('udp4'));
const client = createSocket({type:'udp4', lookup(name,family,cb) {
  assert.equal(family,4);
  process.nextTick(cb,null,name==='local.test' ? '127.0.0.1' : name,4);
}});
assert(server instanceof Socket);
const listening = once(server,'listening');
server.bind(0,'127.0.0.1');
await listening;
const {port} = server.address();
server.on('message',(buf,peer)=>{
  assert.equal(context.getStore(),'server');
  assert(Buffer.isBuffer(buf));
  assert.equal(peer.size,buf.length);
  assert.equal(peer.family,'IPv4');
  assert.equal(peer.port,client.address().port);
  server.send(buf,peer.port,peer.address);
});
const src = Uint8Array.from([1,2,3,4,5,6]);
const view = new DataView(src.buffer,1,4);
for (const [args,expected] of [
  [[[Buffer.from('é'),view,'!']],[195,169,2,3,4,5,33]],
  [[view,1,2],[3,4]],
  [[[]],[]],
  [['after'],[97,102,116,101,114]],
]) {
  const received = once(client,'message');
  let bytes;
  const sent = new Promise(resolve=>client.send(...args,port,'local.test',(err,n)=>{
    assert.ifError(err); bytes = n; resolve();
  }));
  const [[reply,peer]] = await Promise.all([received,sent]);
  assert.equal(peer.port,port);
  assert.equal(bytes,expected.length);
  assert.deepEqual([...reply],expected);
}
await new Promise(resolve=>client.send(Buffer.alloc(70000),port,'local.test',err=>{
  assert.equal(err.code,'EMSGSIZE');
  assert.equal(err.port,port);
  resolve();
}));
await Promise.all([client,server].map(socket=>new Promise(resolve=>socket.close(resolve))));
clearTimeout(guard);
console.log('packets');"#,
    )
    .unwrap();
    check_node_entry(&entry, "packets\n");
}

#[cfg(unix)]
#[test]
fn datagram_send_keeps_original_peer_and_close_drains_callbacks() {
    let dir = TempDir::new("datagram-peers");
    let entry = dir.path().join("connect.mjs");
    std::fs::write(
        &entry,
        r#"import {createSocket} from 'dgram';
import {once} from 'node:events';
import assert from 'node:assert/strict';
const guard = setTimeout(()=>process.exit(2),60000);
const client = createSocket('udp4');
const delivered = [];
let sent = 0;
for (const text of ['first','second']) {
  const receiver = createSocket('udp4');
  const addr = receiver.bindSync({address:'127.0.0.1'});
  delivered.push(once(receiver,'message').then(([msg])=>{
    assert.equal(msg.toString(),text);
    receiver.close();
  }));
  client.connectSync(addr.port,addr.address);
  assert.deepEqual(client.remoteAddress(),addr);
  client.send(text,(err,n)=>{
    assert.ifError(err);
    assert.equal(n,text.length);
    sent++;
  });
  client.disconnect();
  assert.throws(()=>client.remoteAddress(),{code:'ERR_SOCKET_DGRAM_NOT_CONNECTED'});
}
const closed = once(client,'close');
client.close();
await closed;
assert.equal(sent,2);
await Promise.all(delivered);
const abort = new AbortController();
const socket = createSocket({type:'udp4',signal:abort.signal});
const aborted = once(socket,'close');
socket.bind(0,'127.0.0.1',()=>assert.fail('bound after abort'));
abort.abort();
await aborted;
clearTimeout(guard);
console.log('peers');"#,
    )
    .unwrap();
    check_node_entry(&entry, "peers\n");
}

// @ref LLP 0019.003#44-child-processes — require successful worker exit
// and a reply from the original port after the sender closes its copy.
#[cfg(unix)]
#[test]
fn datagram_child_handoff() {
    super::check_source(
        "handoff.cjs",
        r#"const {fork} = require('node:child_process');
const {createSocket,Socket} = require('node:dgram');
const assert = require('node:assert/strict');
const host = '127.0.0.1';
setTimeout(()=>process.exit(2),60000).unref();
if (process.argv[2] === 'worker') {
  process.once('message', (port,socket) => {
    assert(socket instanceof Socket);
    assert.equal(socket.address().port,port);
    socket.once('message', (msg,peer) => {
      assert.equal(String(msg),'request');
      socket.send('reply',peer.port,host,err=>{
        assert.ifError(err);
        socket.close();
      });
    });
    process.send('ready');
  });
} else {
  for (const serialization of ['json','advanced']) {
    const worker = fork(__filename,['worker'],{serialization});
    const listener = createSocket('udp4'), client = createSocket('udp4');
    let reply = false, exited = false;
    const done = () => { if (reply && exited) console.log('replied'); };
    worker.once('exit',(code,sig)=>{
      assert.equal(code,0);
      assert.equal(sig,null);
      exited = true;
      done();
    });
    listener.bind(0,host,()=>{
      const port = listener.address().port;
      worker.once('message',msg=>{
        assert.equal(msg,'ready');
        client.send('request',port,host);
      });
      client.once('message',(buf,peer)=>{
        assert.equal(peer.port,port);
        assert.equal(String(buf),'reply');
        client.close();
        reply = true;
        done();
      });
      worker.send(port,listener);
      assert.equal(listener.address().port,port);
      listener.close();
    });
  }
}"#,
        "replied\nreplied\n",
    );
}

#[cfg(unix)]
#[test]
fn datagram_cluster_shares_ephemeral_port_and_drains_workers() {
    super::check_source(
        "shared.cjs",
        r#"const cluster = require('node:cluster');
const {createSocket} = require('node:dgram');
const assert = require('node:assert/strict');
const host = '127.0.0.1';
const count = () => process.getActiveResourcesInfo().filter(x=>x==='UDPWrap').length;
setTimeout(()=>process.exit(2),60000).unref();
if (cluster.isPrimary) {
  const client = createSocket('udp4');
  let ready = 0, port, exits = 0, replied = false;
  for (let i=0; i<2; i++) {
    const worker = cluster.fork();
    worker.once('message',bound=>{
      port ??= bound;
      assert.equal(bound,port);
      if (++ready === 2) client.send('ping',port,host);
    });
    worker.once('exit',(code,sig)=>{
      assert.equal(code,0);
      assert.equal(sig,null);
      assert(replied);
      if (++exits === 2) console.log('shared');
    });
  }
  client.once('message',(buf,peer)=>{
    assert.equal(String(buf),'pong');
    assert.equal(peer.port,port);
    replied = true;
    client.close();
    cluster.disconnect();
  });
} else {
  const listener = createSocket('udp4').unref();
  listener.once('message',(buf,peer)=>{
    assert.equal(String(buf),'ping');
    listener.send('pong',peer.port,host);
  });
  listener.bind(0,host,()=>{
    assert.equal(count(),0);
    listener.ref();
    assert.equal(count(),1);
    process.send(listener.address().port);
  });
}"#,
        "shared\n",
    );
}

// @ref LLP 0019.003#4-scheduling — ref changes and timer callbacks
// must update the resource snapshot in the same turn.
#[test]
fn datagram_and_timer_resource_lifetimes() {
    let dir = TempDir::new("resources");
    let entry = dir.path().join("resources.mjs");
    std::fs::write(
        &entry,
        r#"import {getActiveResourcesInfo as active} from 'node:process';
import {createServer} from 'node:http';
import {createSocket} from 'node:dgram';
import assert from 'node:assert/strict';
const count = type => active().filter(item=>item===type).length;
const guard = setTimeout(()=>process.exit(2),60000).unref();
const server = createServer();
const socket = createSocket('udp4');
server.listen(0,'127.0.0.1',()=>{
  assert.equal(count('TCPServerWrap'),1);
  server.unref();
  assert.equal(count('TCPServerWrap'),0);
  server.close();
  socket.bind(0,'127.0.0.1',()=>{
    assert.equal(count('UDPWrap'),1);
    socket.unref();
    assert.equal(count('UDPWrap'),0);
    socket.ref();
    assert.equal(count('UDPWrap'),1);
    socket.close(()=>{
      assert.equal(count('UDPWrap'),0);
      const timer = setTimeout(()=>{
        assert.equal(count('Timeout'),1);
        clearTimeout(timer);
        assert.equal(count('Timeout'),0);
        setImmediate(()=>{
          assert.equal(count('Immediate'),0);
          clearTimeout(guard);
          console.log('idle');
        });
        assert.equal(count('Immediate'),1);
      },1);
    });
  });
});"#,
    )
    .unwrap();
    check_node_entry(&entry, "idle\n");
}
