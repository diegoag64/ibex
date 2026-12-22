//! @ref LLP 0019.003#51-duplex-tcp — check the resolver against local
//! servers in source and packaged mode without depending on upstream DNS.
use super::{TempDir, check_node_entry};

#[test]
fn service_records_cancellation_and_timing() {
    let dir = TempDir::new("dns-records");
    let entry = dir.path().join("records.mjs");
    std::fs::write(
        &entry,
        r#"import dns,{setServers} from 'node:dns';
import promises,{Resolver} from 'dns/promises';
import {AsyncLocalStorage} from 'node:async_hooks';
import {PerformanceObserver,performance} from 'node:perf_hooks';
import {createSocket} from 'node:dgram';
import {once} from 'node:events';
import assert from 'node:assert/strict';
const guard=setTimeout(()=>process.exit(2),8000);
const server=createSocket('udp4');
const host='127.0.0.1';
const store=new AsyncLocalStorage();
const entries=[];
const observer=new PerformanceObserver(batch=>entries.push(...batch.getEntriesByType('dns')));
observer.observe({type:'dns'});
server.bind(0,host);
await once(server,'listening');
const servers=[host+':'+server.address().port];
setServers(servers);
assert.deepEqual(promises.getServers(),servers);
const saved=promises.getServers;
promises.setServers([]);
assert.deepEqual(saved(),servers);
assert.deepEqual(dns.getServers(),servers);
assert.deepEqual(promises.getServers(),[]);
setServers(servers);
const resolver=new Resolver({timeout:1000,tries:1});
resolver.setServers(servers);
server.on('message',(msg,peer)=>{
  let off=12;
  while (msg[off]) off+=1+msg[off];
  const type=msg.readUInt16BE(off+1);
  const head=Buffer.from(msg.subarray(0,off+5));
  head.writeUInt16BE(0x8180,2);
  head.writeUInt16BE(1,6);
  head.fill(0,8,12);
  const rr=Buffer.from('c00c000000010000003c0000','hex');
  rr.writeUInt16BE(type,2);
  let body;
  if (type===33) {
    // Priority 2, weight 5, port 27017, db.example.
    body=Buffer.from('000200056989026462076578616d706c6500','hex');
  } else if (type===16) body=Buffer.from([3,102,111,111,3,98,97,114]);
  else if (type===12) body=Buffer.from('026462076578616d706c6500','hex');
  else { head[3]=0x83;head[7]=0;server.send(head,peer.port,peer.address);return; }
  rr.writeUInt16BE(body.length,10);
  server.send(Buffer.concat([head,rr,body]),peer.port,peer.address);
});
const srv=store.run('origin',()=>new Promise((resolve,reject)=>{
  dns.resolveSrv('_db._tcp.example',(err,records)=>{
    assert.equal(store.getStore(),'origin');
    if (err) reject(err); else resolve(records);
  });
}));
const txt=promises.resolveTxt('example');
const reverse=resolver.reverse('192.0.2.1');
assert.throws(()=>resolver.setServers(servers),{code:'ERR_DNS_SET_SERVERS_FAILED'});
const [hosts,text,ptr]=await Promise.all([srv,txt,reverse]);
assert.equal(hosts.length,1);
const {name,port,priority,weight}=hosts[0];
assert.deepEqual([name,port,priority,weight],['db.example',27017,2,5]);
assert.deepEqual(text,[['foo','bar']]);
assert.deepEqual(ptr,['db.example']);
const cancelled=resolver.resolve4('missing.example');
resolver.cancel();
await assert.rejects(cancelled,{code:'ECANCELLED',syscall:'queryA'});
await assert.rejects(resolver.resolve4('missing.example'),{
  code:'ENOTFOUND',syscall:'queryA',hostname:'missing.example'
});
await new Promise(done=>setImmediate(done));
assert(entries.some(e=>e.name==='queryTxt' && e.detail.host==='example'));
assert.equal(performance.getEntriesByType('dns').length,0);
observer.disconnect();
server.close();
clearTimeout(guard);
console.log('records');"#,
    )
    .unwrap();
    check_node_entry(&entry, "records\n");
}

#[test]
fn truncated_udp_retries_over_tcp_with_a_split_length_prefix() {
    let dir = TempDir::new("dns-tcp");
    let entry = dir.path().join("truncated.mjs");
    std::fs::write(
        &entry,
        r#"import {createServer} from 'node:net';
import {createSocket} from 'node:dgram';
import {Resolver} from 'node:dns/promises';
import assert from 'node:assert/strict';
import {once} from 'node:events';
const guard=setTimeout(()=>process.exit(2),8000);
const host='127.0.0.1';
const udp=createSocket('udp4');
const tcp=createServer();
let truncated=0,streams=0;
function header(query,partial) {
  // Copy the ID and question. Drop any additional records from the query.
  let off=12;
  while (query[off]) off+=1+query[off];
  const reply=Buffer.from(query.subarray(0,off+5));
  reply.writeUInt16BE(partial ? 0x8380 : 0x8180,2);
  reply.writeUInt16BE(partial ? 0 : 2,6);
  reply.fill(0,8,12);
  return reply;
}
udp.on('message',(msg,peer)=>{
  truncated++;
  udp.send(header(msg,true),peer.port,peer.address);
});
tcp.on('connection',socket=>{
  streams++;
  let data=Buffer.alloc(0);
  socket.on('data',chunk=>{
    data=Buffer.concat([data,chunk]);
    if (data.length<2 || data.length<2+data.readUInt16BE(0)) return;
    // The alias lasts 10 seconds and the address lasts 60.
    const answer=Buffer.from('c00c000500010000000a000805616c696173c012'+
      '05616c696173c012000100010000003c0004c0000205','hex');
    const frame=Buffer.concat([Buffer.alloc(2),header(data.subarray(2),false),answer]);
    frame.writeUInt16BE(frame.length-2,0);
    socket.write(frame.subarray(0,1));
    setTimeout(()=>socket.end(frame.subarray(1)),5);
  });
});
tcp.listen(0,host);
await once(tcp,'listening');
const port=tcp.address().port;
udp.bind(port,host);
await once(udp,'listening');
const resolver=new Resolver({timeout:2000,tries:1});
resolver.setLocalAddress(host);
resolver.setServers([host+':'+port]);
const records=await resolver.resolve4('alpha.example',{ttl:true});
assert.deepEqual(records,[{address:'192.0.2.5',ttl:10}]);
assert.equal(truncated,1);
assert.equal(streams,1);
udp.close();
tcp.close();
clearTimeout(guard);
console.log('tcp');"#,
    )
    .unwrap();
    check_node_entry(&entry, "tcp\n");
}
