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
const guard = setTimeout(()=>process.exit(2),8000);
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
const guard = setTimeout(()=>process.exit(2),8000);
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
