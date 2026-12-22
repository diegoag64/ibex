//! @ref LLP 0019.003#5-http-server — exercise the server over a real
//! connection as source and in the compiler-free native stub.
use super::check_http_client;

fn check(name: &str, body: &str) {
    let setup = r#"import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {connect} from 'node:net';
import {once} from 'node:events';
const guard = setTimeout(() => process.exit(2),8000);
const listen = async server => {
  server.listen(0,'127.0.0.1');
  await once(server,'listening');
};
const open = server => connect(server.address().port,'127.0.0.1');
"#;
    let program = format!("{setup}{body}\nclearTimeout(guard);\nconsole.log('ok');");
    check_http_client(name, &program, "ok\n");
}

// @ref LLP 0019.003#5-http-server — initialize the receiver provided by
// a function subclass, including its listener and socket state.
#[test]
fn http_and_tcp_constructors_initialize_inherited_receivers() {
    check(
        "inherited.mjs",
        r#"import http from 'node:http';
import net from 'node:net';
import {inherits} from 'node:util';
import {Duplex} from 'node:stream';

function Service(fn) {
  this.tag = 'service';
  assert.equal(http.Server.call(this, {keepAliveTimeout:1234}, fn), undefined);
}
inherits(Service, http.Server);
const service = new Service(function(req, res) {
  assert.equal(this, service);
  assert.equal(this.tag, 'service');
  assert.equal(req.socket.server, service);
  res.end('served');
});
assert(service instanceof http.Server && service instanceof net.Server);
assert.equal(Object.getPrototypeOf(http.Server), net.Server);
assert.equal(service.keepAliveTimeout, 1234);
assert.equal(service.allowHalfOpen, true);
assert.equal(service.listenerCount('request'), 1);
await listen(service);
const [response] = await once(http.get({host:'127.0.0.1', port:service.address().port,
  agent:false}), 'response');
let body = '';
for await (const chunk of response) body += chunk;
assert.equal(body, 'served');
await new Promise(resolve => service.close(resolve));

function Echo(fn) {
  assert.equal(net.Server.call(this, {allowHalfOpen:true}, fn), undefined);
}
Object.setPrototypeOf(Echo.prototype, net.Server.prototype);
function Client() {
  assert.equal(net.Socket.call(this, {highWaterMark:4096}), undefined);
}
inherits(Client, net.Socket);
const echo = new Echo(function(socket) {
  assert.equal(this, echo);
  socket.pipe(socket);
});
await listen(echo);
const client = new Client();
assert(client instanceof Duplex && client instanceof net.Socket);
assert.equal(client.readableHighWaterMark, 4096);
client.connect(echo.address().port, '127.0.0.1');
client.end('hello');
let reply = '';
for await (const chunk of client) reply += chunk;
assert.equal(reply, 'hello');
await new Promise(resolve => echo.close(resolve));

class Derived extends http.Server {}
const modern = new Derived();
assert(modern instanceof Derived && modern instanceof net.Server);
assert(http.Server() instanceof http.Server);
assert(net.Server() instanceof net.Server);
assert(net.Socket() instanceof net.Socket);"#,
    );
}

#[test]
fn socket_options_survive_http_connection_reuse() {
    check(
        "reuse.mjs",
        r#"import {get, Agent} from 'node:http';
let peer;
const server = createServer({noDelay:false, keepAlive:true}, (req, res) => {
  assert.equal(req.socket, peer);
  assert.equal(res.socket, peer);
  assert.equal(peer.setNoDelay(req.url === '/1'), peer);
  assert.equal(peer.setKeepAlive({enable:true, initialDelay:5000, interval:2000, count:3}), peer);
  res.end(req.url);
});
server.on('connection', socket => {
  assert.equal(peer, undefined);
  peer = socket;
  assert.equal(peer.setKeepAlive(false), peer);
});
await listen(server);
const agent = new Agent({keepAlive:true, maxSockets:1});
for (const path of ['/1','/2']) {
  const req = get({host:'127.0.0.1', port:server.address().port, path, agent});
  const [res] = await once(req,'response');
  assert.equal(res.statusCode, 200);
  res.resume();
  await once(res,'end');
}
agent.destroy();
await new Promise(resolve => server.close(resolve));"#,
    );
}

#[test]
fn connect_detaches_both_sockets_with_binary_read_ahead() {
    check(
        "connect.mjs",
        r#"import {request, Agent} from 'node:http';
const server = createServer({shouldUpgradeCallback(){ assert.fail('unexpected upgrade'); }},
  () => assert.fail('unexpected request'));
await listen(server);
const agent = new Agent({keepAlive:true, maxSockets:1});
const target = 'service.example:443';
const opts = {host:'127.0.0.1', port:server.address().port, method:'CONNECT', path:target, agent};
const prefix = Buffer.from([0,255,13,10,42]);
server.once('connect',(req,socket,head)=>{
  assert.equal(req.method,'CONNECT');
  assert.equal(req.url,target);
  assert.equal(req.headers.host,target);
  assert.equal(req.socket,socket);
  assert(req.upgrade && req.complete && socket.allowHalfOpen);
  const parts = [head];
  socket.write('HTTP/1.1 200 OK\r\n\r\nwelcome');
  socket.on('data',chunk=>parts.push(chunk));
  socket.on('end',()=>socket.end(Buffer.concat(parts)));
});
const req = request(opts,()=>assert.fail('unexpected response'));
req.end(prefix);
const [res,socket,head] = await once(req,'connect');
assert(res.complete && res.upgrade);
assert.equal(socket.readableFlowing,null);
assert.equal(agent.totalSocketCount,0);
const chunks = [head];
socket.on('data',chunk=>chunks.push(chunk));
socket.end('done');
await once(socket,'end');
assert.deepEqual(Buffer.concat(chunks),Buffer.concat([Buffer.from('welcome'),prefix,Buffer.from('done')]));
server.once('connect',(req,socket)=>{
  assert.equal(req.headers.host,'localhost');
  socket.end('HTTP/1.1 407 Proxy Authentication Required\r\n\r\n');
});
const denied = request({...opts,headers:{host:'localhost'}});
denied.end();
const [reply,peer] = await once(denied,'connect');
assert.equal(reply.statusCode,407);
peer.destroy();
// Without a connect listener, close without dispatching a request.
const raw = open(server);
raw.on('data',()=>assert.fail('unexpected data'));
raw.write('CONNECT '+target+' HTTP/1.1\r\nHost: '+target+'\r\n\r\n');
await once(raw,'close');
// Only the destination of an authority-form CONNECT can be nonlocal.
for (const [start,host,status] of [
  ['GET /',target,403],
  ['CONNECT '+target,'other.example:443',403],
  ['CONNECT /path','localhost',400],
]) {
  const client = open(server);
  let wire = '';
  client.on('data',chunk=>wire+=chunk);
  client.write(start+' HTTP/1.1\r\nHost: '+host+'\r\nConnection: close\r\n\r\n');
  await once(client,'close');
  assert.equal(Number(wire.split(' ')[1]),status);
}
agent.destroy();
server.close();"#,
    );
}

// @ref LLP 0019.003#51-duplex-tcp — exercise both the clear transport
// and the encrypted connection, including failure before application data.
pub(super) fn verify_raw_tls(dir: &std::path::Path) {
    #[cfg(feature = "crypto")]
    verify_certificate(dir);
    verify_http2(dir);
    let script = r#"import tls, {Server, TLSSocket, convertALPNProtocols} from 'node:tls';
import net from 'node:net';
import {readFileSync} from 'node:fs';
const cert = readFileSync(DIR+'/dev.cert'), key = readFileSync(DIR+'/dev.key');
assert.throws(()=>tls.createServer({cert,key:'bad key'}));
assert.throws(()=>tls.createServer({cert,key,requestCert:true}),{code:'ERR_NOT_IMPLEMENTED'});
assert.throws(()=>convertALPNProtocols(['x'.repeat(256)],{}),{code:'ERR_OUT_OF_RANGE'});
const out = {};
convertALPNProtocols(['echo','v1'],out);
assert.deepEqual([...out.ALPNProtocols],[4,101,99,104,111,2,118,49]);
const data = Buffer.alloc(384*1024+7,97);
data[data.length-1] = 98;
for (const wrapped of [false,true]) {
  const events = [];
  let serverVersion, clientVersion;
  const credentials = {cert:Buffer.from(cert), key:Buffer.from(key)};
  const protocols = Buffer.from(out.ALPNProtocols);
  const server = new Server({...credentials, ALPNProtocols:protocols},function(socket) {
    events.push('secure');
    assert.equal(this,server);
    assert(socket instanceof TLSSocket && socket instanceof net.Socket);
    assert.equal(socket.server,server);
    assert.equal(socket.servername,'localhost');
    assert.equal(socket.remoteAddress,'127.0.0.1');
    assert.equal(socket.authorized,false);
    assert.equal(socket.secureConnecting,false);
    assert.equal(socket.alpnProtocol,wrapped ? false : 'echo');
    serverVersion = socket.getProtocol();
    server.getConnections((err,n)=>{ assert.ifError(err); assert.equal(n,1); });
    server.close();
    socket.pipe(socket);
  });
  assert(server instanceof net.Server && server instanceof tls.Server);
  credentials.cert.fill(0);
  credentials.key.fill(0);
  protocols.fill(0);
  server.on('connection',s=>{ assert(!(s instanceof TLSSocket)); events.push('tcp'); });
  server.on('tlsClientError',err=>assert.fail(err));
  await listen(server);
  const closed = once(server,'close');
  const address = wrapped ? {socket:open(server)} : {port:server.address().port,host:'127.0.0.1'};
  const client = tls.connect({...address, ca:cert, servername:'localhost',
    ALPNProtocols:wrapped ? undefined : ['v1','echo']});
  const chunks = [];
  client.once('secureConnect',()=>{ clientVersion = client.getProtocol(); });
  client.on('data',chunk=>chunks.push(chunk));
  const ended = once(client,'end');
  client.end(data);
  await Promise.all([ended,closed]);
  assert(client.authorized);
  assert(['TLSv1.2','TLSv1.3'].includes(clientVersion));
  assert.equal(clientVersion,serverVersion);
  assert.equal(client.alpnProtocol,wrapped ? false : 'echo');
  assert.deepEqual(Buffer.concat(chunks),data);
  assert.deepEqual(events,['tcp','secure']);
}
const server = tls.createServer({cert,key,handshakeTimeout:100},()=>assert.fail('invalid handshake'));
await listen(server);
for (const silent of [false,true]) {
  const failed = once(server,'tlsClientError');
  const raw = open(server);
  raw.on('error',()=>{}).resume();
  if (!silent) raw.write('GET / HTTP/1.1\r\n\r\n');
  const [err,socket] = await failed;
  assert(socket instanceof TLSSocket);
  assert.equal(socket.remoteAddress,'127.0.0.1');
  assert.equal(err.code,silent ? 'ERR_TLS_HANDSHAKE_TIMEOUT' : 'ERR_TLS_HANDSHAKE_FAILED');
  raw.destroy();
}
await new Promise(resolve=>server.close(resolve));"#;
    check("tls-echo.mjs", &script.replace("DIR", &format!("{dir:?}")));
}

// @ref LLP 0019.003#54-http2-server — cross several stream windows
// per upload, then reuse the TLS listener with an HTTP/1.1 client.
fn verify_http2(dir: &std::path::Path) {
    let script = r#"import {createServer as plain,createSecureServer,connect as dial,
  Http2ServerRequest,Http2ServerResponse} from 'node:http2';
import {get} from 'node:https';
import {readFileSync} from 'node:fs';
const cert = readFileSync(DIR+'/dev.cert'), key = readFileSync(DIR+'/dev.key');
for (const secure of [false,true]) {
  const count = 8, tls = {ca:cert,servername:'localhost'};
  const server = secure ? createSecureServer({cert,key,allowHTTP1:true}) : plain();
  let sessions = 0, requests = 0;
  const streams = new Set();
  server.on('session',session=>{
    sessions++;
    assert.equal(session.encrypted,secure);
    assert.equal(session.alpnProtocol,secure ? 'h2' : 'h2c');
  });
  server.on('stream',(stream,headers)=>{
    assert.equal(headers[':method'],'POST');
    streams.add(stream);
  });
  server.on('request',(req,res)=>{
    requests++;
    if (req.httpVersion === '1.1') {
      assert.ok(secure);
      res.end('fallback');
      return;
    }
    assert.ok(req instanceof Http2ServerRequest && res instanceof Http2ServerResponse);
    assert.ok(streams.has(req.stream));
    assert.equal(req.stream,res.stream);
    assert.equal(req.httpVersion,'2.0');
    assert.equal(req.scheme,secure ? 'https' : 'http');
    assert.equal(req.socket.remotePort,req.stream.session.socket.remotePort);
    const parts = [];
    req.on('data',part=>parts.push(part));
    req.on('end',()=>{
      assert.throws(()=>{ res.statusCode = 100; },{code:'ERR_HTTP2_INFO_STATUS_NOT_ALLOWED'});
      res.setHeader('X-Endpoint',req.url);
      res.writeHead(201,[['x-method',req.method],['set-cookie','a=1'],['set-cookie','b=2']]);
      assert.throws(()=>res.writeHead(200),{code:'ERR_HTTP2_HEADERS_SENT'});
      res.write('reply:');
      res.end(Buffer.concat(parts));
    });
  });
  await listen(server);
  const port = server.address().port;
  const client = dial((secure ? 'https' : 'http')+'://127.0.0.1:'+port,secure ? tls : {});
  await Promise.all(Array.from({length:count},async(_,i)=>{
    const body = Buffer.alloc(196631+i,97+i), parts = [];
    const stream = client.request({':path':'/'+i,':method':'POST'});
    stream.on('data',c=>parts.push(c));
    const head = once(stream,'response'), end = once(stream,'end');
    stream.end(body);
    const [headers] = await head;
    assert.equal(headers[':status'],201);
    assert.equal(headers['x-endpoint'],'/'+i);
    assert.equal(headers['x-method'],'POST');
    assert.deepEqual(headers['set-cookie'],['a=1','b=2']);
    await end;
    assert.deepEqual(Buffer.concat(parts),Buffer.concat([Buffer.from('reply:'),body]));
  }));
  await new Promise(done=>client.close(done));
  if (secure) await new Promise((resolve,reject)=>{
    get({...tls,agent:false,port,host:'127.0.0.1'},res=>{
      const chunks = [];
      res.on('data',b=>chunks.push(b));
      res.on('end',()=>{ assert.equal(Buffer.concat(chunks).toString(),'fallback'); resolve(); });
    }).on('error',reject);
  });
  await new Promise(done=>server.close(done));
  assert.equal(streams.size,count);
  assert.equal(requests,count+Number(secure));
  assert.equal(sessions,1);
}"#;
    check("http2-serve.mjs", &script.replace("DIR", &format!("{dir:?}")));
}

// @ref LLP 0019.003#54-http2-server — a peer can reset before a
// response or between writes without ending the shared session.
#[test]
fn http2_peer_resets_leave_siblings_and_listener_alive() {
    check(
        "http2-reset.mjs",
        r#"import * as h2 from 'node:http2';
import {AsyncLocalStorage} from 'node:async_hooks';
const context = new AsyncLocalStorage();
const server = h2.createServer();
let aborted = 0, closed = 0, offered = 0;
server.on('stream',(stream,headers)=>{
  offered++;
  assert.equal(context.getStore(),'listener');
  stream.on('aborted',()=>{ aborted++; });
  stream.on('close',()=>{ closed++; });
  if (headers[':path'] === '/early') return;
  stream.respond({':status':201});
  if (headers[':path'] === '/late') stream.write('starting');
  else stream.end('ok');
});
await context.run('listener',()=>listen(server));
const client = h2.connect('http://127.0.0.1:'+server.address().port);
for (const path of ['/early','/late']) {
  const incoming = once(server,'stream');
  const req = client.request({':path':path});
  const response = path === '/late' ? once(req,'response') : null;
  const [stream] = await incoming;
  const done = once(stream,'close');
  if (response) await response;
  req.close(h2.constants.NGHTTP2_CANCEL);
  await done;
  assert.equal(stream.rstCode,h2.constants.NGHTTP2_CANCEL);
}
const forbidden = client.request({':authority':'example.invalid'});
const denied = once(forbidden,'response');
forbidden.resume();
assert.equal((await denied)[0][':status'],403);
const sibling = client.request({':path':'/sibling'});
const end = once(sibling,'end'), response = once(sibling,'response');
let text = '';
sibling.on('data',chunk=>{ text += chunk; });
assert.equal((await response)[0][':status'],201);
await end;
assert.equal(text,'ok');
await new Promise(done=>client.close(done));
await new Promise(done=>server.close(done));
assert.equal(offered,3);
assert.equal(aborted,2);
assert.equal(closed,3);"#,
    );
}

// @ref LLP 0019.003#54-http2-server — refuse extra streams when
// metadata would exceed the session budget. Return credit on reset.
#[test]
fn http2_admission_recovers_and_destroy_finishes_once() {
    check(
        "http2-admission.mjs",
        r#"import {createServer as plain,connect as dial,constants} from 'node:http2';
const server = plain({maxSessionMemory:1,settings:{maxConcurrentStreams:30}});
const accepted = [];
let refused = 0, finishes = 0;
server.on('request',(req,res)=>{
  if (req.url === '/discard') {
    res.on('finish',()=>{
      finishes++;
      assert.equal(res.headersSent,false);
      res.destroy();
    });
    res.destroy();
    return;
  }
  accepted.push(once(res,'close'));
  res.flushHeaders();
});
await listen(server);
const client = dial('http://127.0.0.1:'+server.address().port);
const headers = {'x-large':'a'.repeat(49152)};
const streams = Array.from({length:24},()=>client.request(headers));
await Promise.all(streams.map(req=>once(req,'response').catch(err=>{
  assert.equal(err.code,'ERR_HTTP2_STREAM_ERROR');
  assert.equal(req.rstCode,constants.NGHTTP2_REFUSED_STREAM);
  refused++;
})));
assert.ok(accepted.length > 0 && refused > 0);
assert.equal(accepted.length+refused,streams.length);
const closed = streams.filter(req=>!req.destroyed).map(req=>{
  const done = once(req,'close');
  req.close(constants.NGHTTP2_CANCEL);
  return done;
});
await Promise.all([...closed,...accepted]);
const last = client.request({...headers,':path':'/discard'});
last.on('response',()=>assert.fail('destroy committed headers'));
const end = once(last,'end');
last.resume();
await end;
await new Promise(done=>client.close(done));
await new Promise(done=>server.close(done));
assert.equal(finishes,1);"#,
    );
}

// @ref LLP 0019.003#32-binary-data — Vite reads SANs after starting
// HTTPS. Reuse the ephemeral certificate for both deployment modes.
#[cfg(feature = "crypto")]
fn verify_certificate(dir: &std::path::Path) {
    let script = r#"import crypto, {X509Certificate, subtle, webcrypto} from 'node:crypto';
import {readFileSync} from 'node:fs';
const pem = readFileSync(DIR+'/dev.cert');
assert.equal(crypto.X509Certificate,X509Certificate);
assert.equal(subtle,webcrypto.subtle);
assert.equal(typeof subtle.digest,'function');
assert.throws(()=>new X509Certificate(42),{code:'ERR_INVALID_ARG_TYPE'});
assert.throws(()=>new X509Certificate('bad'),{code:'ERR_OSSL_PEM_NO_START_LINE'});
const x = new X509Certificate(pem);
assert.equal(x.subject,'CN=localhost');
assert.equal(x.issuer,x.subject);
assert.equal(x.subjectAltName,'DNS:localhost, IP Address:127.0.0.1');
assert.equal(x.ca,false);
assert.equal(x.raw,x.raw);
assert.ok(x.validToDate > x.validFromDate);
assert.match(x.serialNumber,/^[0-9A-F]+$/);
const padded = Buffer.concat([Buffer.from('!'),x.raw,Buffer.from('?')]);
const der = new DataView(padded.buffer,padded.byteOffset+1,x.raw.length);
const y = new X509Certificate(der);
const z = new X509Certificate(pem.toString()+pem.toString());
padded.fill(0);
x.raw.fill(0);
const legacy = x.toLegacyObject();
assert.equal(legacy.subject.CN,'localhost');
assert.equal(legacy.issuer.CN,'localhost');
assert.equal(legacy.subjectaltname,x.subjectAltName);
assert.equal(legacy.bits,2048);
assert.equal(legacy.exponent,'0x10001');
assert.equal(legacy.modulus.length,512);
assert.equal(legacy.fingerprint256,y.fingerprint256);
assert.ok(legacy.raw.equals(y.raw));
legacy.raw.fill(0);
assert.ok(x.toLegacyObject().raw.equals(y.raw));
for (const other of [y,z]) {
  assert.equal(other.toJSON(),pem.toString());
  assert.equal(x.toString(),other.toString());
  assert.equal(x.fingerprint,other.fingerprint);
  assert.equal(x.fingerprint256,other.fingerprint256);
  assert.equal(x.fingerprint512,other.fingerprint512);
}
assert.equal(x.fingerprint256,crypto.hash('sha256',y.raw).toUpperCase().match(/../g).join(':'));"#;
    check("certificate.mjs", &script.replace("DIR", &format!("{dir:?}")));
}

pub(super) fn verify_tunnel(dir: &std::path::Path) {
    let script = r#"import https from 'node:https';
import tls from 'node:tls';
import {readFileSync} from 'node:fs';
import {request} from 'node:http';
const cert = readFileSync(DIR+'/dev.cert'), key = readFileSync(DIR+'/dev.key');
const body = Buffer.alloc(384*1024+1,97);
let hits = 0;
const origin = https.createServer({cert,key}, (req,res)=>{
  hits++;
  assert.equal(req.url,'/wrapped');
  const chunks = [];
  req.on('data',chunk=>chunks.push(chunk));
  req.on('end',()=>{
    assert.deepEqual(Buffer.concat(chunks),body);
    res.writeHead(200,{'Content-Length':body.length, Connection:'close'});
    res.end(body);
  });
});
await listen(origin);
for (const [nested,halfOpen] of [[false,false],[true,false],[true,true]]) {
  const proxy = nested ? https.createServer({cert,key}) : createServer();
  await listen(proxy);
  const target = 'localhost:'+origin.address().port;
  proxy.on('connect',(req,client,head)=>{
    assert.equal(req.url,target);
    const local = open(origin);
    // A relay must still forward the client's last TLS record when
    // the origin finishes sending first.
    local.allowHalfOpen = true;
    local.on('connect',()=>{
      client.write('HTTP/1.1 200 OK\r\n\r\n');
      if (head.length) local.write(head);
      local.pipe(client).pipe(local);
    });
  });
  const send = nested ? https.request : request;
  const req = send({ca:cert,host:'127.0.0.1',port:proxy.address().port,method:'CONNECT',path:target});
  req.end();
  const [,socket,head] = await once(req,'connect');
  if (head.length) socket.unshift(head);
  const secure = tls.connect({socket,servername:'localhost',ca:cert});
  if (halfOpen) secure.allowHalfOpen = true;
  assert(secure.encrypted && !secure.authorized);
  const response = [];
  secure.on('data',chunk=>response.push(chunk));
  const verified = once(secure,'secureConnect');
  secure.write('POST /wrapped HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nContent-Length: '+body.length+'\r\n\r\n');
  secure.write(body);
  await verified;
  assert(secure.authorized);
  assert.equal(secure.remotePort,proxy.address().port);
  await once(secure,'end');
  if (halfOpen) {
    // @ref LLP 0019.003#52-http-client — the inner TLS writer still
    // needs the outer session after the response reaches EOF.
    await new Promise(resolve => setImmediate(resolve));
    assert.equal(socket.writableEnded,false);
    secure.end();
  }
  const bytes = Buffer.concat(response);
  const split = bytes.indexOf('\r\n\r\n');
  assert(split > 0);
  assert.deepEqual(bytes.subarray(split+4),body);
  proxy.close();
}
for (const options of [{servername:'wrong.example',ca:cert},{servername:'localhost'}]) {
  const raw = open(origin);
  const bad = tls.connect({...options,socket:raw},()=>assert.fail('unexpected verification'));
  const closed = new Promise(resolve=>raw.once('close',resolve));
  bad.write('GET /unverified HTTP/1.1\r\nHost: localhost\r\n\r\n');
  await once(bad,'error');
  await closed;
  assert(!bad.authorized);
}
assert.equal(hits,3);
origin.close();"#;
    check("tunnel.mjs", &script.replace("DIR", &format!("{dir:?}")));
}

#[test]
fn server_message_classes_control_streaming_limits() {
    check(
        "message-constructors.mjs",
        r#"import {IncomingMessage, ServerResponse} from 'node:http';
import {inherits} from 'node:util';
function Request(socket) {
  IncomingMessage.call(this,socket);
  this.original = socket;
}
inherits(Request,IncomingMessage);
class Reply extends ServerResponse {
  constructor(req,options) {
    super(req,options);
    this.mark = options.highWaterMark;
  }
}
const server = createServer({IncomingMessage:Request,ServerResponse:Reply,highWaterMark:512},(req,res)=>{
  assert(req instanceof Request);
  assert(res instanceof Reply);
  assert.equal(req.original,req.socket);
  assert.equal(res.req,req);
  assert.equal(req.readableHighWaterMark,512);
  assert.equal(req.socket.writableHighWaterMark,512);
  assert.equal(res.writableHighWaterMark,res.mark);
  assert.equal(res.mark,512);
  let input = '';
  req.on('data',part=>input+=part);
  req.on('end',()=>{
    res.cork();
    res.cork();
    assert.equal(res.write(input.repeat(300)),false);
    assert.ok(res.writableLength >= 900);
    res.uncork();
    assert.ok(res.writableNeedDrain);
    res.once('drain',()=>{
      assert.equal(res.writableNeedDrain,false);
      assert.equal(res.writableLength,0);
      res.end('!');
    });
    res.uncork();
  });
});
await listen(server);
const reply = await fetch('http://127.0.0.1:'+server.address().port+'/',{method:'POST',body:'abc'});
assert.equal(await reply.text(),'abc'.repeat(300)+'!');
await new Promise(resolve=>server.close(resolve));"#,
    );
}

#[test]
fn assigned_response_flushes_buffered_writes_in_order() {
    check(
        "assigned-response.mjs",
        r#"import {ServerResponse} from 'node:http';
import {Writable} from 'node:stream';
const chunks = [], calls = [];
const dest = new Writable({highWaterMark:1,write(data,encoding,done) {
  chunks.push(Buffer.from(data));
  setImmediate(done);
}});
const res = new ServerResponse({method:'GET',httpVersionMajor:1,httpVersionMinor:1});
res.sendDate = false;
res.setHeader('Content-Length','5');
const finished = once(res,'finish');
res.write('A',()=>{
  calls.push('A');
  res.write('D',()=>calls.push('D'));
  res.end('E',()=>calls.push('E'));
});
res.write(Buffer.from('B'),()=>calls.push('B'));
res.write('C',()=>calls.push('C'));
assert.equal(chunks.length,0);
res.assignSocket(dest);
await finished;
assert.equal(res.writableFinished,true);
assert.deepEqual(calls,['A','B','C','D','E']);
assert.equal(Buffer.concat(chunks).toString().split('\r\n\r\n')[1],'ABCDE');"#,
    );
}

#[test]
fn client_write_failure_reaches_repeated_end_callbacks() {
    check(
        "failed-end.mjs",
        r#"import {request} from 'node:http';
import {Duplex} from 'node:stream';
const failure = new Error('write failed');
const dest = new Duplex({read(){},write(data,encoding,done){done(failure);}});
const req = request({createConnection:()=>dest,method:'POST'});
const closed = new Promise(resolve=>req.once('close',resolve));
const error = once(req,'error');
req.on('finish',()=>assert.fail('failed request finished'));
const write = new Promise(resolve=>req.write('data',resolve));
const end = new Promise(resolve=>req.end(resolve));
assert.equal(await write,failure);
assert.equal((await error)[0],failure);
const reason = await end;
assert.ok(reason instanceof Error);
assert.equal(await new Promise(resolve=>req.end(resolve)),reason);
await closed;
assert.equal(req.writableFinished,false);"#,
    );
}

// @ref LLP 0019.003#5-http-server — hold the reader while the response
// exceeds the bounded body channel, then check every byte before EOF.
#[test]
fn ending_the_server_socket_flushes_the_response_before_close() {
    check(
        "http-socket-end.mjs",
        r#"
const data = Buffer.alloc(128 * 1024, 97);
const count = 24;
let finishes = 0;
const server = createServer((req, res) => {
  const socket = req.socket;
  req.resume();
  res.setHeader("Content-Length", data.length * count);
  for (let i = 0; i < count; i++) res.write(data);
  res.end();
  socket.end(() => finishes++);
  assert(socket.writableEnded);
});
await listen(server);
const peer = open(server);
peer.write("GET / HTTP/1.1\r\nHost: localhost\r\n\r\n");
await new Promise(resolve => setTimeout(resolve, 25));
const chunks = [];
peer.on("data", chunk => chunks.push(chunk));
await once(peer, "end");
const reply = Buffer.concat(chunks);
const boundary = reply.indexOf("\r\n\r\n");
assert(boundary > 0);
const headers = reply.subarray(0, boundary).toString().split("\r\n");
assert.deepEqual(headers.filter(x => /^connection:/i.test(x)).map(x => x.toLowerCase()),
                 ["connection: keep-alive"]);
const body = reply.subarray(boundary + 4);
assert.equal(body.length, data.length * count);
assert(body.equals(Buffer.alloc(body.length, 97)));
server.close();
await once(server, "close");
assert.equal(finishes, 1);
"#,
    );
}

// @ref LLP 0019.003#5-http-server — verify both directions at actual wire boundaries.
#[test]
fn chunked_response_trailers_survive_backpressure_and_socket_reuse() {
    check(
        "response-trailers.mjs",
        r#"
import {request} from 'node:http';
const fragment = Buffer.from('0\r\n\r\nHTTP/1.1 200 OK\r\nX-CaSe: fake\r\n\r\n\xff','latin1');
const payload = Buffer.concat(Array.from({length:1024},()=>fragment));
const server = createServer({uniqueHeaders:['x-list']},(req,res)=>{
  req.resume();
  res.setHeader('x-CaSe','yes');
  if (req.url === '/fixed') {
    res.addTrailers({'X-Skip':'ignored'});
    res.end('fixed');
    return;
  }
  if (req.url === '/close') {
    res.removeHeader('Connection');
    res.removeHeader('Content-Length');
    res.removeHeader('Transfer-Encoding');
    res.end('until EOF');
    return;
  }
  for (let i=0;i<128;i++) res.setHeader('X-extra'+i,'v');
  res.setHeader('Trailer','X-a, X-list');
  res.flushHeaders();
  for (let i=0;i<48;i++) res.write(payload);
  res.addTrailers({'Old':'discard'});
  res.addTrailers([['x-A','one'],['X-a','two'],['X-list',['a','b']]]);
  res.end();
});
await listen(server);
async function get(path) {
  const req = request({host:'127.0.0.1',port:server.address().port,path});
  const reply = once(req,'response');
  req.end();
  const [res] = await reply;
  assert.deepEqual(res.rawHeaders.slice(0,2),['x-CaSe','yes']);
  const parts = [];
  for await (const part of res) parts.push(part);
  return {res,body:Buffer.concat(parts)};
}
const {body,res} = await get('/');
assert.equal(res.headers['x-extra127'],'v');
assert.equal(body.length,payload.length*48);
for (let i=0; i<body.length; i+=payload.length)
  assert.ok(body.subarray(i,i+payload.length).equals(payload));
assert.deepEqual(res.rawTrailers,['x-A','one','X-a','two','X-list','a; b']);
assert.deepEqual(res.trailersDistinct['x-a'],['one','two']);
const next = await get('/fixed');
assert.equal(next.body.toString(),'fixed');
assert.deepEqual(next.res.rawTrailers,[]);
const last = await get('/close');
assert.equal(last.body.toString(),'until EOF');
assert.equal(last.res.httpVersion,'1.1');
for (const key of ['content-length','transfer-encoding','connection'])
  assert.equal(last.res.headers[key],undefined);
server.close();
"#,
    );
}

#[test]
fn fragmented_upload_trailers_precede_the_next_pipelined_head() {
    check(
        "request-trailers.mjs",
        r#"
const server = createServer((req,res)=>{
  if (req.url === '/first') {
    req.once('end',()=>{
      assert.deepEqual(req.rawTrailers,['X-t','one','x-T','two']);
      assert.deepEqual(req.trailersDistinct['x-t'],['one','two']);
      res.writeHead(200,{'X-FiRst':'a'});
      res.addTrailers({'X-CheCk':'ok'});
      res.end('done');
    });
    req.resume();
  } else {
    res.setHeader('X-SeConD','b');
    res.end('second');
  }
});
await listen(server);
const socket = open(server);
let text = '';
socket.setEncoding('latin1');
socket.on('data',x=>text+=x);
const end = once(socket,'end');
socket.write("POST /first HTTP/1.1\r\nHost: localhost\r\nTransfer-Encoding: chunked\r\n\r\n");
const body = "0\r\nX-t: bad\r\n\r\n";
socket.write(body.length.toString(16)+";k=v\r\n"+body+"\r\n0\r\nX-t: o");
await new Promise(r=>setTimeout(r,10));
socket.write("ne\r\nx-T: two\r\n\r\nGET /second HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
await end;
assert.ok(text.includes('\r\nX-FiRst: a\r\n'));
assert.ok(text.includes('4\r\ndone\r\n0\r\nX-CheCk: ok\r\n\r\nHTTP/1.1 200 OK\r\n'));
assert.ok(text.includes('\r\nX-SeConD: b\r\n'));
assert.ok(text.endsWith('\r\n\r\nsecond'));
socket.destroy();
server.close();
"#,
    );
}

#[test]
fn early_response_still_delivers_buffered_request_trailers() {
    check(
        "early-trailers.mjs",
        r#"
import {request} from 'node:http';
let done;
const read = new Promise(resolve=>done=resolve);
const server = createServer((req,res)=>{
  server.close();
  req.once('end',()=>{
    assert.ok(req.complete);
    assert.deepEqual(req.rawTrailers,['x-EnD','received']);
    done();
  });
  req.resume();
  res.setHeader('Trailer','X-Ack');
  res.addTrailers({'X-Ack':'accepted'});
  res.end('ok');
});
await listen(server);
const req = request({host:'127.0.0.1',port:server.address().port,method:'POST',
  headers:{'Transfer-Encoding':'chunked'}});
const reply = once(req,'response');
req.addTrailers({'x-EnD':'received'});
req.end('hello');
const [res] = await reply;
const end = once(res,'end');
res.resume();
await Promise.all([read,end]);
assert.deepEqual(res.rawTrailers,['X-Ack','accepted']);
"#,
    );
}

// @ref LLP 0019.003#5-http-server — exercise both normal and read-ahead
// dispatch with a real TCP peer. Assert the presentation as well as the map.
#[test]
fn raw_fields_survive_body_and_pipeline_boundaries() {
    check(
        "wire-fields.mjs",
        r#"import {request, Agent} from 'node:http';
const requests = [];
const server = createServer({joinDuplicateHeaders:true,uniqueHeaders:['X-List'],
  rejectNonStandardBodyWrites:true},(req,res)=>{
  requests.push([req.url,req.rawHeaders,req.headers,req.headersDistinct]);
  req.resume();
  res.sendDate = false;
  res.setHeader('X-List',['first','second']);
  res.setHeaders(new Map([['Set-Cookie',['a=1','b=2']]]));
  if (req.method === 'HEAD') {
    res.writeHead(204);
    assert.throws(()=>res.write('body'),{code:'ERR_HTTP_BODY_NOT_ALLOWED'});
  } else {
    assert.throws(()=>res.writeHead(99),{code:'ERR_HTTP_INVALID_STATUS_CODE'});
    res.writeHead(201,'Saved entry',['X-Part','a','X-Part','b','X-Wire','caf\xe9']);
  }
  assert.throws(()=>res.setHeader('X-Late','1'),{
    code:'ERR_HTTP_HEADERS_SENT',message:'Cannot set headers after they are sent to the client'
  });
  res.end();
});
await listen(server);
async function send(method,headers,options) {
  const req = request({host:'127.0.0.1',port:server.address().port,method,headers,...options});
  const answer = once(req,'response');
  req.end(method === "POST" ? "body" : undefined);
  if (Array.isArray(headers)) assert.deepEqual(req.getHeaderNames(),[]);
  else assert.deepEqual(req.getRawHeaderNames(),['X-Only','Host']);
  const [res] = await answer;
  assert.equal(res.headers.date,undefined);
  assert.equal(res.headers['x-list'],'first; second');
  assert.deepEqual(res.headers['set-cookie'],['a=1','b=2']);
  if (method !== 'HEAD') {
    assert.equal(res.statusMessage,'Saved entry');
    assert.deepEqual(res.headersDistinct['x-part'],['a','b']);
    assert.equal(res.headers['x-wire'],'caf\xe9');
  }
  res.resume();
  await once(res,'end');
}
const fields = ['HoST','localhost','X-Test','first','User-Agent','a','x-TEST','caf\xe9','User-Agent','b'];
await send('GET',fields);
assert.deepEqual(requests[0][1].slice(0,fields.length),fields);
assert.equal(requests[0][2]['user-agent'],'a, b');
assert.deepEqual(requests[0][3]['x-test'],['first','caf\xe9']);
await send('HEAD',{'X-Only':['a','b']},{uniqueHeaders:['x-only']});
assert.equal(requests[1][2]['x-only'],'a; b');

const agent = new Agent({keepAlive:true,maxSockets:1});
try {
  await send('POST',fields.concat(['Transfer-Encoding','chunked']),{agent});
  await send('GET',fields,{agent});
  assert.deepEqual(requests[3][1].slice(0,fields.length),fields);
} finally { agent.destroy(); }

async function pipeline(withBody) {
  const peer = open(server);
  const index = requests.length;
  let replies = '';
  peer.setEncoding('latin1');
  peer.on('data',s=>{replies+=s;});
  await once(peer,'connect');
  const end = once(peer,'end');
  peer.write((withBody?'POST':'GET')+' /a HTTP/1.1\r\nHost: localhost\r\nX-F');
  await new Promise(ok=>setTimeout(ok,5));
  peer.write('irst: 1\r\n'+(withBody?'Content-Length: 4\r\n\r\nbody':'\r\n')+
    'GET /b HTTP/1.1\r\nHost: localhost\r\nX-Name: a\r\nY: b\r\nx-NAME: c\r\nConnection: close\r\n\r\n');
  await end;
  assert.equal(requests[index][1][2],'X-First');
  assert.deepEqual(requests[index+1][1].slice(2,8),['X-Name','a','Y','b','x-NAME','c']);
  assert.equal(replies.split('HTTP/1.1 201 Saved entry').length,3);
}
await pipeline(false);
await pipeline(true);
await new Promise(resolve=>server.close(resolve));"#,
    );
}

// @ref LLP 0019.003#5-http-server — send the second request only after
// receiving part of the first reply. Neither handler can finish alone.
#[test]
fn pipelined_requests_are_dispatched_while_streaming() {
    check(
        "stream-pipeline.mjs",
        r#"const replies = [], finished = [];
const server = createServer((req,res) => {
  replies.push(res);
  res.on('finish',() => finished.push(req.url));
  if (req.url === '/1') {
    res.write('start');
  } else {
    assert.equal(req.socket,replies[0].socket);
    assert.equal(res.socket,null);
    if (req.url === '/3') {
      replies[2].end('three');
      replies[1].end('two');
      replies[0].end('one');
    }
  }
});
await listen(server);
const peer = open(server);
const request = i => 'GET /'+i+' HTTP/1.1\r\nHost: localhost\r\n'+
  (i === 3 ? 'Connection: close\r\n' : '')+'\r\n';
let data = '', sent = false;
peer.on('data',chunk => {
  data += chunk;
  if (!sent && data.includes('start')) {
    sent = true;
    peer.write(request(2)+request(3));
  }
});
peer.write(request(1));
await once(peer,'close');
assert.deepEqual(finished,['/1','/2','/3']);
assert.deepEqual(data.match(/start|one|two|three/g),['start','one','two','three']);
await new Promise(resolve => server.close(resolve));
"#,
    );
}

#[test]
fn pipelined_request_preserves_active_response_timeout() {
    check(
        "pipeline-timeout.mjs",
        r#"const seen = [], timedOut = [];
const server = createServer((req,res) => {
  seen.push(req.url);
  if (req.url === '/1') return res.end('first');
  res.setTimeout(100, () => timedOut.push(req.url));
});
server.on('timeout',socket => socket.destroy());
await listen(server);
const peer = open(server);
peer.resume();
peer.write([1,2,3].map(i => 'GET /'+i+' HTTP/1.1\r\nHost: localhost\r\n\r\n').join(''));
await once(peer,'close');
assert.deepEqual(seen,['/1','/2','/3']);
assert.deepEqual(timedOut,['/2']);
await new Promise(resolve => server.close(resolve));
"#,
    );
}

// @ref LLP 0019.003#5-http-server — fill the 16-request read-ahead
// window. Only the first reply frees a slot for the last request.
#[test]
fn pipelined_reads_resume_after_one_reply_without_more_input() {
    check(
        "pipeline-resume.mjs",
        r#"const seen = [], batch = [];
const server = createServer((req,res) => {
  seen.push(req.url);
  if (seen.length <= 17) {
    batch.push(res);
    if (batch.length === 17) {
      const first = batch.shift();
      setTimeout(() => first.end('first'), 10);
    }
  } else {
    for (const next of batch) next.end('held');
    res.end('last');
  }
});
await listen(server);
const peer = open(server);
let data = '';
peer.on('data', part => data += part);
const paths = Array.from({length:18}, (_,i) => '/'+i);
peer.write(paths.map((path,i) => 'GET '+path+' HTTP/1.1\r\nHost: localhost\r\n'+
  (i === paths.length-1 ? 'Connection: close\r\n' : '')+'\r\n').join(''));
await once(peer,'close');
assert.deepEqual(seen,paths);
const replies = data.split('HTTP/1.1 ').slice(1);
assert.equal(replies.length,18);
assert.ok(replies[0].endsWith('first'));
assert.ok(replies[17].endsWith('last'));
await new Promise(resolve => server.close(resolve));
"#,
    );
}

#[test]
fn pipelined_responses_keep_their_own_request_number() {
    check(
        "pipeline-limit.mjs",
        r#"const waiting = [], seen = [], dropped = [];
const server = createServer((req,res) => {
  waiting.push(res);
  seen.push(req.url);
  if (waiting.length === 4) {
    while (waiting.length) {
      const next = waiting.pop();
      next.end('reply'+next.req.url);
    }
  }
});
server.maxRequestsPerSocket = 40;
server.on('dropRequest', req => dropped.push(req.url));
await listen(server);
const peer = open(server);
let data = '';
peer.on('data', chunk => data += chunk);
const paths = Array.from({length:42}, (_,i) => '/'+i);
peer.write(paths.map((path,i) => 'GET '+path+' HTTP/1.1\r\nHost: localhost\r\n'+
  (i === paths.length-1 ? 'Connection: close\r\n' : '')+'\r\n').join(''));
await once(peer,'close');
assert.deepEqual(seen,paths.slice(0,40));
assert.deepEqual(dropped,paths.slice(40));
const replies = data.split('HTTP/1.1 ').slice(1);
assert.equal(replies.length,42);
for (let i = 0; i < 40; i++) {
  assert(replies[i].endsWith('reply/'+i));
  assert(replies[i].includes('Connection: '+(i === 39 ? 'close' : 'keep-alive')));
}
assert(replies[40].startsWith('503 ') && replies[41].startsWith('503 '));
await new Promise(resolve => server.close(resolve));
"#,
    );
}

#[test]
fn pipeline_keeps_upload_framing_and_host_checks() {
    check(
        "pipeline-boundaries.mjs",
        r#"const requests = [];
const server = createServer((req,res) => {
  requests.push(req.url);
  if (req.url === '/first') setImmediate(() => res.end('first'));
  else {
    let data = '';
    req.on('data', chunk => data += chunk);
    req.on('end', () => res.end(data));
  }
});
await listen(server);
async function send(tail) {
  const peer = open(server);
  let data = '';
  peer.on('data', chunk => data += chunk);
  peer.write('GET /first HTTP/1.1\r\nHost: localhost\r\n\r\n'+tail);
  await once(peer,'close');
  return data;
}
const payload = 'bytes\r\n\r\nGET / HTTP/1.1\r\n\r\n';
const upload = await send('POST /upload HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n'+
  'Content-Length: '+payload.length+'\r\n\r\n'+payload);
assert(upload.endsWith(payload));
const rejected = await send('GET /other HTTP/1.1\r\nHost: example.com\r\nConnection: close\r\n\r\n');
assert.deepEqual(rejected.match(/HTTP\/1\.1 \d+/g),['HTTP/1.1 200','HTTP/1.1 403']);
assert.deepEqual(requests,['/first','/upload','/first']);
await new Promise(resolve => server.close(resolve));
"#,
    );
}

#[test]
fn idle_connections_and_shutdown() {
    check(
        "idle.mjs",
        r#"let calls = 0, accepted;
const server = createServer((req,res) => {
  assert.equal(req.socket,accepted);
  assert.equal(req.httpVersion,'1.1');
  calls++;
  server.closeIdleConnections();
  setImmediate(() => res.end('served'));
});
await listen(server);
const first = once(server,'connection');
const empty = open(server);
empty.resume();
const emptyClosed = once(empty,'close');
[accepted] = await first;
assert.equal(accepted.remoteAddress,'127.0.0.1');
server.closeIdleConnections();
await emptyClosed;
assert.equal(calls,0);

const second = once(server,'connection');
const active = open(server);
[accepted] = await second;
const data = [];
active.on('data',chunk => data.push(chunk));
const finished = once(active,'close');
active.write('GET / HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n');
await finished;
assert.match(Buffer.concat(data).toString(),/served$/);
assert.equal(calls,1);
const last = once(server,'connection');
const silent = open(server);
silent.resume();
const closed = once(silent,'close');
await last;
server.closeAllConnections();
await closed;
await new Promise(resolve => server.close(resolve));
"#,
    );
}

// @ref LLP 0019.003#5-http-server — a Node receiver can consume more
// than the per-request limit for a buffered Web handler.
#[test]
fn node_uploads_can_exceed_the_web_body_limit() {
    check(
        "large-upload.mjs",
        r#"const seen = [];
const server = createServer((req,res) => {
  let bytes = 0;
  req.on('data', chunk => {
    if (!bytes) {
      req.pause();
      setImmediate(() => req.resume());
    }
    bytes += chunk.length;
  });
  req.on('end', () => {
    seen.push([req.url,req.complete,bytes]);
    res.end(String(bytes));
  });
});
await listen(server);
const url = 'http://127.0.0.1:' + server.address().port;
const block = new Uint8Array(64 * 1024);
const size = 65 * block.length + 3;
for (const path of ['/sized','/chunked']) {
  let left = size;
  const body = new ReadableStream({
    pull(c) {
      if (left === 0) return c.close();
      const chunk = block.subarray(0,left);
      left -= chunk.length;
      c.enqueue(chunk);
    }
  });
  const headers = path === '/sized' ? {'content-length': String(size)} : {};
  const r = await fetch(url + path,{method:'POST',duplex:'half',body,headers});
  assert.equal(r.status,200);
  assert.equal(await r.text(),String(size));
}
assert.deepEqual(seen,[['/sized',true,size],['/chunked',true,size]]);
await new Promise(resolve => server.close(resolve));
"#,
    );
}

// @ref LLP 0019.003#5-http-server — a peer reset can reach the host
// through either half of a streaming echo.
#[test]
fn interrupted_upload_reports_one_reset_to_the_reader_and_pipeline() {
    check(
        "interrupted-upload.mjs",
        r#"import {pipeline} from 'node:stream';
for (const chunked of [false,true]) {
  for (const mode of ['read','echo','reply']) {
    const events = [];
    let client, finish;
    const done = new Promise(resolve => { finish = resolve; });
    const server = createServer((req,res) => {
      const signal = req.signal;
      req.on('aborted', () => events.push(['aborted',req.aborted,signal.aborted]));
      signal.addEventListener('abort', () => events.push('signal'));
      res.on('close', () => events.push(['response',res.writableFinished]));
      req.on('error', err => events.push(['error',err.code,err.message]));
      req.on('close', () => {
        events.push(['close',req.complete,req.errored?.code]);
        if (mode === 'read') finish();
      });
      if (mode !== 'reply') req.once('data', () => client.destroy());
      if (mode === 'read') req.resume();
      else pipeline(req,res,err => {
        events.push(['pipeline',err?.code]);
        finish();
      });
    });
    await listen(server);
    client = open(server);
    if (mode === 'reply') client.once('data', () => client.destroy());
    const body = chunked ? 'Transfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n'
                         : 'Content-Length: 12\r\n\r\nhello';
    client.write('POST / HTTP/1.1\r\nHost: localhost\r\n' + body);
    await done;
    await new Promise(resolve => server.close(resolve));
    const expected = [['aborted',true,false],'signal',['response',false],
      ['error','ECONNRESET','aborted'],['close',false,'ECONNRESET']];
    if (mode !== 'read') expected.push(['pipeline','ECONNRESET']);
    assert.deepEqual(events,expected);
  }
}
"#,
    );
}

// @ref LLP 0019.003#5-http-server — complete on the wire need not mean
// the application has consumed the request or sent its response.
#[test]
fn bodyless_requests_keep_their_socket_until_the_response_finishes() {
    check(
        "abort-get.mjs",
        r#"import {get} from 'node:http';
let report;
const failure = new Promise(resolve => { report = resolve; });
const server = createServer((req,res) => {
  if (req.url === '/stop') {
    req.destroy(new Error('stop'));
    return;
  }
  req.on('error', err => report([req.complete,req.aborted,err.code,err.message]));
  res.write('started');
});
await listen(server);
const options = {hostname:'127.0.0.1',port:server.address().port,agent:false};
const [err] = await once(get({...options,path:'/stop'}),'error');
assert.equal(err.code,'ECONNRESET');
const req = get({...options,path:'/pending'});
const [res] = await once(req,'response');
const closed = new Promise(resolve => res.once('close',resolve));
req.abort();
await closed;
const error = await failure;
await new Promise(resolve => server.close(resolve));
assert.deepEqual(error,[true,true,'ECONNRESET','aborted']);
"#,
    );
}

// @ref LLP 0019.003#52-http-client — an aborted waiter keeps its place
// until the socket is released but never writes to it.
#[test]
fn cancelled_agent_waiter_yields_the_socket_to_the_next_request() {
    check(
        "abort-queued.mjs",
        r#"import {Agent,get} from 'node:http';
const agent = new Agent({maxSockets:1,keepAlive:true});
const observed = [];
let release;
const server = createServer((req,res) => {
  observed.push(req.url);
  res.write('a');
  if (req.url === '/first') release = () => res.end('b');
  else res.end('b');
});
await listen(server);
const request = path => get({host:'127.0.0.1',port:server.address().port,agent,path});
const [first] = await once(request('/first'),'response');
const socket = first.socket;
const cancelled = request('/cancelled');
const closed = once(cancelled,'close');
cancelled.abort();
const next = request('/next');
await once(cancelled,'abort');
assert.equal(cancelled.destroyed,true);
assert.equal(cancelled.closed,false);
assert.deepEqual(Object.values(agent.requests),[[cancelled,next]]);
release();
first.resume();
const [last] = await once(next,'response');
assert.equal(last.socket,socket);
last.resume();
await Promise.all([closed,once(last,'end')]);
assert.equal(Object.keys(agent.requests).length,0);
assert.deepEqual(observed,['/first','/next']);
agent.destroy();
await new Promise(resolve => server.close(resolve));
"#,
    );
}

#[test]
fn headers_and_upload_have_distinct_timeouts() {
    check(
        "deadline.mjs",
        r#"assert.throws(() => createServer({headersTimeout:101,requestTimeout:100}), {code:'ERR_OUT_OF_RANGE'});
assert.equal(createServer({requestTimeout:100}).headersTimeout,100);
const seen = [];
const server = createServer({headersTimeout:250,requestTimeout:500,connectionsCheckingInterval:20},
  (req,res) => {
    seen.push(req.url);
    req.on('error',()=>{});
    req.resume();
    if (req.url === '/early') res.write('first');
  });
await listen(server);
async function receive(input) {
  const peer = open(server);
  let data = '';
  peer.setEncoding('utf8');
  peer.on('data',chunk => {data += chunk;});
  const closed = once(peer,'close');
  if (input) peer.write(input);
  await closed;
  return data;
}
const incomplete = path => 'POST /'+path+' HTTP/1.1\r\nHost: localhost\r\nContent-Length: 8\r\n\r\nx';
const [silent,partial,body,early] = await Promise.all([
  receive(''),receive('GET / HTTP/1.1\r\nHost: '),receive(incomplete('body')),receive(incomplete('early'))
]);
assert.equal(silent,'HTTP/1.1 408 Request Timeout\r\nConnection: close\r\n\r\n');
assert.equal(partial,silent);
assert.equal(body,silent);
assert.match(early,/^HTTP\/1.1 200 OK/);
assert.match(early,/first/);
assert(!early.includes('408'));
assert.deepEqual(seen.sort(),['/body','/early']);
await new Promise(resolve => server.close(resolve));
"#,
    );
}

#[test]
fn pipeline_request_limit_preserves_wire_order() {
    check(
        "limit.mjs",
        r#"const seen = [], dropped = [];
const server = createServer((req,res) => {
  seen.push(req.url);
  req.resume();
  req.on('end',() => res.end('reply'+req.url));
});
server.maxRequestsPerSocket = 2;
server.on('dropRequest',(req,socket) => {
  assert.equal(socket,req.socket);
  dropped.push(req.url);
});
await listen(server);
const peer = open(server);
let data = '';
peer.setEncoding('utf8');
peer.on('data',chunk => {
  data += chunk;
  if (data.includes('503 Service Unavailable') && data.endsWith('0\r\n\r\n')) peer.end();
});
const req = i => 'POST /'+i+' HTTP/1.1\r\nHost: localhost\r\nContent-Length: 1\r\n\r\nx';
peer.write(req(1)+req(2)+req(3));
await once(peer,'close');
assert.deepEqual(seen,['/1','/2']);
assert.deepEqual(dropped,['/3']);
const responses = data.split('HTTP/1.1 ').slice(1);
assert.equal(responses.length,3);
assert.match(responses[0],/Keep-Alive: timeout=5, max=2/);
assert.match(responses[0],/reply\/1$/);
assert.match(responses[1],/Connection: close/);
assert.match(responses[1],/reply\/2$/);
assert.match(responses[2],/^503 Service Unavailable/);
await new Promise(resolve => server.close(resolve));
"#,
    );
}

#[test]
fn removed_connection_header_preserves_http_version_semantics() {
    check(
        "removed.mjs",
        r#"const server = createServer((req,res) => {
  res.removeHeader('Connection');
  res.on('finish',() => assert.equal(req.socket.writableEnded,req.httpVersion === '1.0'));
  res.end('hello');
});
await listen(server);
const reusable = open(server);
let data = '';
reusable.setEncoding('utf8');
const request = 'GET / HTTP/1.1\r\nHost: localhost\r\n\r\n';
reusable.on('data',chunk => {
  data += chunk;
  if (data.endsWith('hello')) {
    if (data.split('hello').length === 2) reusable.write(request);
    else reusable.end();
  }
});
reusable.write(request);
await once(reusable,'close');
assert.equal(data.split('hello').length,3);
assert(!/\r\nConnection:/i.test(data));
const legacy = open(server);
let response = '';
legacy.setEncoding('utf8');
legacy.on('data',chunk => response += chunk);
legacy.write('GET / HTTP/1.0\r\nHost: localhost\r\n\r\n');
await once(legacy,'close');
assert.match(response,/^HTTP\/1\.1 200 OK\r\n/);
assert.ok(response.endsWith('hello'));
await new Promise(resolve => server.close(resolve));
"#,
    );
}

#[test]
fn server_does_not_reclaim_upgraded_sockets() {
    check(
        "handoff.mjs",
        r#"const server = createServer(() => assert.fail('ordinary HTTP handler'));
server.on('upgrade',(req,socket,head) => {
  assert.equal(head.toString(),'start');
  server.closeAllConnections();
  server.closeIdleConnections();
  socket.on('data',data => socket.end('echo '+data));
  socket.write('ready');
});
await listen(server);
const client = open(server);
let data = '';
client.setEncoding('utf8');
client.on('data',chunk => {
  data += chunk;
  if (data === 'ready') client.write('after');
});
client.write('GET / HTTP/1.1\r\nHost: localhost\r\nConnection: Upgrade\r\nUpgrade: echo\r\n\r\nstart');
await once(client,'close');
assert.equal(data,'readyecho after');
await new Promise(resolve => server.close(resolve));
"#,
    );
}
