use super::{TempDir, ibex_bin};
use std::process::Command;

// @ref LLP 0019.003#52-http-client — run the same applications against the standalone source and stub hosts.
pub(super) fn check_http_client(name: &str, script: &str, expected: &str) {
    let dir = TempDir::new("http_client");
    let entry = dir.path().join(name);
    let exe = dir.path().join("client");
    std::fs::write(&entry, script).unwrap();
    let build = crate::compat::trusted(Command::new(ibex_bin()))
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
        crate::compat::trusted(Command::new(ibex_bin()))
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

// @ref LLP 0019.003#52-http-client — an independent peer requires a
// client certificate. Check the presented leaf on every connection.
pub(super) fn verify_client_contexts(dir: &std::path::Path) {
    use rustls::{
        RootCertStore, ServerConfig, ServerConnection, StreamOwned, server::WebPkiClientVerifier,
    };
    use rustls_pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject};
    use std::{
        io::{Read, Write},
        net::TcpListener,
        sync::Arc,
        time::Duration,
    };

    let cert = CertificateDer::from_pem_file(dir.join("dev.cert")).unwrap();
    let key = PrivateKeyDer::from_pem_file(dir.join("dev.key")).unwrap();
    let mut roots = RootCertStore::empty();
    roots.add(cert.clone()).unwrap();
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let verifier = WebPkiClientVerifier::builder_with_provider(Arc::new(roots), provider.clone())
        .build()
        .unwrap();
    let config = ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_client_cert_verifier(verifier)
        .with_single_cert(vec![cert.clone()], key)
        .unwrap();
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let peer = std::thread::spawn(move || {
        let config = Arc::new(config);
        for _ in 0..4 {
            let (socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let conn = ServerConnection::new(config.clone()).unwrap();
            let mut tls = StreamOwned::new(conn, socket);
            let mut data = [0; 4];
            tls.read_exact(&mut data).unwrap();
            assert_eq!(&data, b"ping");
            assert_eq!(&tls.conn.peer_certificates().unwrap()[0], &cert);
            tls.write_all(b"pong").unwrap();
            tls.conn.send_close_notify();
            tls.flush().unwrap();
        }
    });
    let script = r#"import tls, {SecureContext, createSecureContext, DEFAULT_MIN_VERSION, DEFAULT_MAX_VERSION} from 'node:tls';
import {connect} from 'node:net';
import https from 'node:https';
import h2 from 'node:http2';
import {once} from 'node:events';
import {readFileSync} from 'node:fs';
import assert from 'node:assert/strict';
const guard = setTimeout(()=>process.exit(2),10000);
const cert = readFileSync(DIR+'/dev.cert'), key = readFileSync(DIR+'/dev.key');
assert.equal(DEFAULT_MIN_VERSION,'TLSv1.2');
assert.equal(DEFAULT_MAX_VERSION,'TLSv1.3');
assert(tls.SecureContext() instanceof SecureContext);
assert(new SecureContext() instanceof SecureContext);
assert.throws(()=>createSecureContext({cert,key:'bad key'}));
assert.throws(()=>createSecureContext({cert}),{code:'ERR_INVALID_ARG_VALUE'});
assert.throws(()=>createSecureContext({ca:[42]}),{code:'ERR_INVALID_ARG_TYPE'});
assert.throws(()=>createSecureContext({minVersion:'TLSv2'}),{code:'ERR_TLS_INVALID_PROTOCOL_VERSION'});
assert.throws(()=>tls.connect({port:PORT,secureContext:{}}),{code:'ERR_INVALID_ARG_TYPE'});
const pem = {cert:Buffer.from(cert),key:Buffer.from(key),ca:Buffer.from(cert)};
const first = createSecureContext({...pem,ca:[pem.ca],maxVersion:'TLSv1.2'});
const second = createSecureContext({ca:cert,minVersion:'TLSv1.3'});
assert(first instanceof SecureContext);
assert.deepEqual(pem.key,key);
for (const buf of Object.values(pem)) buf.fill(0);
const host = '127.0.0.1', servername = 'localhost';
for (const wrapped of [false,true]) {
  const opts = wrapped ? {socket:connect(PORT,host),cert,key,ca:cert} :
    {host,port:PORT,secureContext:first,ca:[]};
  const client = tls.connect({...opts,servername});
  const data = [];
  client.on('data',chunk=>data.push(chunk));
  await once(client,'secureConnect');
  assert.equal(client.getProtocol(),wrapped ? 'TLSv1.3' : 'TLSv1.2');
  const legacy = client.getPeerCertificate();
  assert.ok(Buffer.isBuffer(legacy.raw));
  const original = Buffer.from(legacy.raw);
  legacy.raw.fill(0);
  assert.ok(client.getPeerCertificate(true).raw.equals(original));
  const x509 = client.getPeerX509Certificate();
  const Certificate = process.getBuiltinModule('crypto')?.X509Certificate;
  if (Certificate) {
    assert.ok(x509 instanceof Certificate);
    assert.ok(x509.raw.equals(original));
    assert.equal(legacy.subject.CN,'localhost');
    assert.equal(legacy.fingerprint256,x509.fingerprint256);
  } else assert.equal(x509,undefined);
  const ended = once(client,'end');
  client.write('ping');
  await ended;
  assert.equal(Buffer.concat(data).toString(),'pong');
}
const server = h2.createSecureServer({cert:[cert],key:[key],requestCert:false,enableTrace:false,allowHTTP1:true},(req,res)=>res.end(req.httpVersion));
assert.throws(()=>h2.createSecureServer({cert,key,requestCert:true}),{code:'ERR_NOT_IMPLEMENTED'});
assert.throws(()=>h2.createSecureServer({cert,key:[key,key]}),{code:'ERR_NOT_IMPLEMENTED'});
server.listen(0,host);
await once(server,'listening');
const port = server.address().port;
const session = h2.connect('https://'+host+':'+port,{servername,secureContext:first});
const request = session.request();
const chunks = [];
request.on('data',chunk=>chunks.push(chunk));
request.end();
await once(request,'end');
assert.equal(Buffer.concat(chunks).toString(),'2.0');
await new Promise(resolve=>session.close(resolve));
const supplied = h2.connect('https://'+host+':'+port,{createConnection(){
  return tls.connect({host,port,servername,secureContext:first,ALPNProtocols:['h2']});
}});
const reply = supplied.request();
const order = [];
supplied.on('connect',()=>order.push('connect'));
reply.on('ready',()=>order.push('ready'));
const body = [];
reply.on('data',chunk=>body.push(chunk));
await once(reply,'end');
assert.equal(Buffer.concat(body).toString(),'2.0');
assert.deepEqual(order,['connect','ready']);
assert.equal(supplied.socket.alpnProtocol,'h2');
await new Promise(resolve=>supplied.close(resolve));
const wrong = h2.connect('https://'+host+':'+port,{createConnection(){
  return tls.connect({host,port,servername,secureContext:first,ALPNProtocols:['http/1.1']});
}});
assert.equal((await once(wrong,'error'))[0].code,'ERR_TLS_HANDSHAKE_FAILED');
const agent = new https.Agent({keepAlive:true,maxSockets:1,maxTotalSockets:1});
function get(opts) {
  return new Promise((resolve,reject)=>{
    const req = https.get({host,port,servername,agent,...opts},res=>{
      const result = [res.socket.getProtocol(),req.reusedSocket];
      res.on('end',()=>resolve(result));
      res.resume();
    });
    req.on('error',reject);
  });
}
const pending = [get({secureContext:first}),get({secureContext:second})];
agent.options.secureContext = first;
assert.deepEqual(await Promise.all(pending),[['TLSv1.2',false],['TLSv1.3',false]]);
delete agent.options.secureContext;
assert.deepEqual(await get({secureContext:second}),['TLSv1.3',true]);
assert.deepEqual(await get({secureContext:first}),['TLSv1.2',false]);
await assert.rejects(get({secureContext:createSecureContext({ca:[]}),ca:cert}),{code:'ERR_TLS_HANDSHAKE_FAILED'});
await assert.rejects(get({secureContext:first,servername:'wrong.invalid'}),{code:'ERR_TLS_HANDSHAKE_FAILED'});
agent.destroy();
await new Promise(resolve=>server.close(resolve));
clearTimeout(guard);
console.log('verified');"#;
    let script = script
        .replace("DIR", &format!("{dir:?}"))
        .replace("PORT", &port.to_string());
    check_http_client("contexts.mjs", &script, "verified\n");
    peer.join().unwrap();
}

// @ref LLP 0019.003#53-http2-client — the advertised port cannot
// accept a connection. Only the supplied socket reaches this peer.
#[test]
fn http2_supplied_socket_and_bidirectional_trailers() {
    check_http_client(
        "adopt.mjs",
        r#"import {createServer,connect} from 'node:http2';
import {connect as dial} from 'node:net';
import {once} from 'node:events';
import assert from 'node:assert/strict';
const guard = setTimeout(()=>process.exit(2),10000);
let accepted = 0, supplied = 0;
const authority = '127.0.0.1:0';
const server = createServer({settings:{maxConcurrentStreams:11,initialWindowSize:8192}});
server.on('session',()=>accepted++);
server.on('stream',(s,h)=>{
  assert.equal(h[':authority'],authority);
  if (h[':path'] === '/status') {
    s.on('end',()=>s.respond({':status':200,'grpc-status':'3'},{endStream:true}));
    s.resume();
    return;
  }
  s.respond({':status':200},{waitForTrailers:true});
  let n=0;
  s.on('data',b=>{ n+=b.length; });
  s.on('trailers',t=>assert.equal(t['x-size'],String(n)));
  s.on('wantTrailers',()=>setImmediate(()=>s.sendTrailers({'x-count':n})));
  s.on('end',()=>s.end('got '+n));
});
server.listen(0,'127.0.0.1');
await once(server,'listening');
for (const early of [true,false]) {
  const socket=dial(server.address().port,'127.0.0.1');
  if (!early) await once(socket,'connect');
  const client=connect('http://'+authority,{createConnection(url){
    assert.equal(url.port,'0');
    supplied++;
    return socket;
  }});
  const connected=once(client,'connect');
  const remote=once(client,'remoteSettings');
  const local=once(client,'localSettings');
  await connected;
  assert.equal(client.socket.remotePort,server.address().port);
  const [settings]=await remote;
  assert.equal(settings.maxConcurrentStreams,11);
  assert.equal(client.remoteSettings.initialWindowSize,8192);
  await local;
  assert.equal(client.pendingSettingsAck,false);
  const n=196613;
  const req=client.request({':method':'POST'},{waitForTrailers:true});
  assert.throws(()=>req.sendTrailers({}),{code:'ERR_HTTP2_TRAILERS_NOT_READY'});
  req.on('wantTrailers',()=>{
    assert.throws(()=>req.sendTrailers({':status':200}),{code:'ERR_HTTP2_INVALID_PSEUDOHEADER'});
    req.sendTrailers({'x-size':String(n)});
    assert.throws(()=>req.sendTrailers({}),{code:'ERR_HTTP2_TRAILERS_ALREADY_SENT'});
  });
  const trailers=once(req,'trailers');
  let data='';
  req.on('data',b=>{ data+=b; });
  const closed=once(req,'close');
  req.end(Buffer.alloc(n,97));
  assert.equal((await trailers)[0]['x-count'],String(n));
  await closed;
  assert.equal(req.sentTrailers['x-size'],String(n));
  assert.equal(data,'got '+n);
  for (let i=0;i<12;i++) {
    const rejected=client.request({':method':'POST',':path':'/status'});
    const statuses=[];
    rejected.on('response',fields=>statuses.push(fields['grpc-status']));
    rejected.resume();
    const end=once(rejected,'close');
    rejected.end('x');
    await end;
    assert.deepEqual(statuses,['3']);
  }
  const done=once(socket,'close');
  await new Promise(done=>client.close(done));
  await done;
}
assert.equal(accepted,2);
assert.equal(supplied,2);
await new Promise(done=>server.close(done));
clearTimeout(guard);
console.log('ok');"#,
        "ok\n",
    );
}

// @ref LLP 0019.003#54-http2-server — a status and one field fit
// exactly. Adding one byte must fail before committing the response.
#[test]
fn http2_response_trailers_and_header_block_limit() {
    check_http_client(
        "response-trailers.mjs",
        r#"import {createServer,connect} from 'node:http2';
import {once} from 'node:events';
import assert from 'node:assert/strict';
const guard = setTimeout(()=>process.exit(2),10000);
const server = createServer({maxSendHeaderBlockLength:58},(req,res)=>{
  res.sendDate = false;
  if (req.url === '/large') {
    res.stream.on('frameError',(type,code)=>{ errors.push([type,code]); });
    res.stream.on('error',e=>errors.push(e.code));
    res.setHeader('abc','tests');
  } else {
    res.setHeader('abc','test');
    res.write('ok');
    res.addTrailers({'X-Tag':'value'});
    res.setTrailer('X-End',42);
  }
  res.end();
});
const errors = [];
server.listen(0,'127.0.0.1');
await once(server,'listening');
const client = connect('http://127.0.0.1:'+server.address().port);
const req = client.request();
const trailers = once(req,'trailers');
const closed = once(req,'close');
let text = '';
req.on('data',b=>{ text+=b; });
const [fields] = await trailers;
assert.equal(fields['x-tag'],'value');
assert.equal(fields['x-end'],'42');
await closed;
assert.equal(text,'ok');
const done = once(client,'close');
const large = client.request({':path':'/large'});
large.on('response',()=>assert.fail('oversized response'));
large.resume();
assert.equal((await once(large,'error'))[0].code,'ERR_HTTP2_STREAM_ERROR');
assert.equal(large.rstCode,6);
await done;
assert.deepEqual(errors,[[1,6],'ERR_HTTP2_STREAM_ERROR']);
await new Promise(resolve=>server.close(resolve));
clearTimeout(guard);
console.log('ok');"#,
        "ok\n",
    );
}

// @ref LLP 0019.003#53-http2-client — clean peer shutdown must not
// overtake the last body or reset in the client's VM queue.
#[test]
fn http2_client_drains_replies_before_session_close() {
    check_http_client(
        "session-end.mjs",
        r#"import {createServer,connect} from 'node:http2';
import {once} from 'node:events';
import assert from 'node:assert/strict';
const guard = setTimeout(()=>process.exit(2),10000);
for (const mode of ['payload','empty','destroy']) {
  for (let i=0; i<8; i++) {
    const server = createServer((req,res)=>{
      const session = req.stream.session;
      res.on('finish',()=>session.close());
      if (mode === 'destroy') res.destroy();
      else res.end(mode === 'payload' ? 'reply' : '');
    });
    server.listen(0,'127.0.0.1');
    await once(server,'listening');
    const session = connect('http://127.0.0.1:'+server.address().port);
    const closed = once(session,'close');
    const req = session.request();
    const events = [];
    let body = '';
    if (mode === 'payload') req.pause();
    req.on('response',headers=>{
      events.push(headers[':status']);
      if (mode === 'payload') setImmediate(()=>req.resume());
    });
    req.on('data',chunk=>{ body += chunk; });
    req.on('end',()=>{ events.push('end'); session.close(); });
    await closed;
    assert.deepEqual(events,mode === 'destroy' ? ['end'] : [200,'end']);
    assert.equal(req.rstCode,0);
    assert.equal(body,mode === 'payload' ? 'reply' : '');
    await new Promise(done=>server.close(done));
  }
}
clearTimeout(guard);
console.log('ok');"#,
        "ok\n",
    );
}

// @ref LLP 0019.003#53-http2-client — preserve the peer's reset code,
// any data ahead of it, and the next request on the same connection.
#[test]
fn http2_client_distinguishes_cancellation_from_refusal() {
    check_http_client(
        "resets.mjs",
        r#"import {createServer,connect} from 'node:http2';
import {once} from 'node:events';
import assert from 'node:assert/strict';
const guard = setTimeout(()=>process.exit(2),10000);
const server = createServer((req,res)=>{
  res.stream.on('error',()=>{});
  if (req.url === '/ok') return res.end('ok');
  if (req.url === '/after') return res.write('first',()=>res.stream.close(8));
  res.stream.close(Number(req.url.slice(1)));
});
server.listen(0,'127.0.0.1');
await once(server,'listening');
const client = connect('http://127.0.0.1:'+server.address().port);
for (const method of ['GET','POST']) {
  for (const mode of [0,2,7,8,'after']) {
    const req = client.request({':path':'/'+mode,':method':method});
    const events = [];
    let body = '';
    req.on('data',chunk=>{ body += chunk; });
    req.on('aborted',()=>events.push('aborted'));
    req.on('finish',()=>events.push('finish'));
    req.on('end',()=>events.push('end'));
    req.on('error',err=>events.push(err.code));
    await new Promise(done=>req.once('close',done));
    assert.equal(req.rstCode,mode === 'after' ? 8 : mode);
    assert.equal(body,mode === 'after' ? 'first' : '');
    const expected = method === 'POST' ? ['aborted','finish'] : ['finish'];
    expected.push(mode === 2 || mode === 7 ? 'ERR_HTTP2_STREAM_ERROR' : 'end');
    assert.deepEqual(events,expected);
  }
}
const last = client.request({':path':'/ok'});
let text = '';
last.on('data',chunk=>{ text += chunk; });
await once(last,'end');
assert.equal(text,'ok');
await new Promise(done=>client.close(done));
await new Promise(done=>server.close(done));
clearTimeout(guard);
console.log('ok');"#,
        "ok\n",
    );
}

// @ref LLP 0019.003#47-node-and-web-streams — a router can consume an
// IncomingMessage through the Fetch API and tee the body for middleware.
#[test]
fn node_streams_as_request_and_response_bodies() {
    check_http_client(
        "bodies.mjs",
        r#"
import {Readable} from 'node:stream';
import assert from 'node:assert/strict';
import http from "node:http";
import {once} from "node:events";
const url = "http://localhost/upload";
const stream = Readable.from([Buffer.from('{"n":'),Buffer.from("42}")]);
const request = new Request(url, {method:"POST",body:stream,duplex:"half"});
assert.equal(request.duplex,"half");
assert.equal(request.headers.get("content-type"),null);
assert.equal(request.bodyUsed,false);
const copy = request.clone();
assert.deepEqual(await request.json(),{n:42});
assert.equal(request.bodyUsed,true);
assert.equal(await copy.text(),'{"n":42}');
await assert.rejects(request.text(),TypeError);
let released = 0;
const response = new Response({
  [Symbol.asyncIterator]() {
    return {next:async()=>({value:"é"}), return:async()=>{released++;return {done:true}}};
  }
});
const reader = response.body.getReader();
const chunk = (await reader.read()).value;
assert.equal(chunk.constructor,Uint8Array);
assert.deepEqual([...chunk],[195,169]);
await reader.cancel();
assert.equal(released,1);
const err = new Error("bad body");
await assert.rejects(new Response({async *[Symbol.asyncIterator]() {throw err}}).bytes(),e=>e===err);
for (const opt of [{},{duplex:"full"},{duplex:"half",keepalive:true},{duplex:"half",mode:"no-cors"}]) {
  assert.throws(()=>new Request(url,{method:"POST",body:Readable.from([]),...opt}),TypeError);
}
assert.equal(await new Response([1,2]).text(),"1,2");

const server = http.createServer(async (incoming,outgoing)=>{
  const req = new Request(url,{method:incoming.method,body:incoming,duplex:"half"});
  const {value} = await req.json();
  outgoing.end(String(value.length));
});
server.listen(0,"127.0.0.1");
await once(server,"listening");
try {
  const input = JSON.stringify({value:"🌍".repeat(40000)});
  const res = await fetch("http://127.0.0.1:"+server.address().port+"/upload",{method:"POST",body:input});
  assert.equal(await res.text(),"80000");
} finally { server.close(); }
console.log("ok");
"#,
        "ok\n",
    );
}

// @ref LLP 0019.003#47-node-and-web-streams — verify the same upload
// behavior in the source host and a packaged executable.
#[test]
fn fetch_uploads_follow_transport_demand_and_do_not_replay() {
    check_http_client(
        "upload.mjs",
        r#"
import http from 'node:http';
import { once } from 'node:events';
import { Readable } from 'node:stream';
import assert from 'node:assert/strict';

const watchdog = setTimeout(() => { throw Error("upload stalled"); }, 12000);
let acknowledge;
const first = new Promise(resolve => { acknowledge = resolve; });
let arrivals = 0;
const server = http.createServer((req,res) => {
  arrivals++;
  req.on("error", () => {});
  let total = 0;
  req.on("data", part => {
    if (req.url === "/split" && !total) acknowledge(part[0]);
    total += part.length;
  });
  req.on("end", () => {
    if (req.url.startsWith("/redirect")) res.writeHead(+req.url.slice(9),{location:"/target"});
    res.end([req.method,total,req.headers["content-type"] || "-"].join(" "));
  });
});
server.listen(0,"127.0.0.1");
await once(server,"listening");
const base = "http://127.0.0.1:" + server.address().port;
const post = body => ({method:"POST",duplex:"half",body});
try {
  async function* parts() {
    yield Buffer.from([42]);
    assert.equal(await first,42);
    yield new Uint8Array(0);
    yield "🌍";
    yield Buffer.alloc(256 * 1024 + 7,3);
  }
  const req = new Request(base + "/split", post(Readable.from(parts())));
  const job = fetch(req);
  assert.ok(req.bodyUsed && req.body.locked);
  assert.equal(await (await job).text(),"POST 262156 -");
  assert.equal(req.body.locked,false);
  await assert.rejects(fetch(req), TypeError);
  await assert.rejects(fetch(base,{method:"POST",body:Readable.from([])}), TypeError);
  const web = new ReadableStream({start(c) {
    c.enqueue(new Uint16Array([0,1,2]).subarray(1));
    c.enqueue("42");
    c.close();
  }});
  assert.equal(await (await fetch(base,post(web))).text(),"POST 6 -");
  const redirect = (code,mode) => fetch(base + "/redirect" + code, {
    ...post(Readable.from(["hello"])),headers:{"content-type":"text/plain"},redirect:mode
  });
  const follow = await redirect(303,"follow");
  assert.ok(follow.redirected);
  assert.equal(await follow.text(),"GET 0 -");
  const manual = await redirect(307,"manual");
  assert.equal(manual.status,307);
  assert.equal(await manual.text(),"POST 5 text/plain");
  for (const status of [301,302,307,308]) await assert.rejects(redirect(status,"follow"),TypeError);
  assert.equal(arrivals,9);
  console.log("ok");
} finally {
  clearTimeout(watchdog);
  server.close();
}
"#,
        "ok\n",
    );
}

// @ref LLP 0019.003#47-node-and-web-streams — preserve identity across
// the transition from pending headers to a live streaming body.
#[test]
fn fetch_retains_the_abort_reason_through_headers_and_body() {
    check_http_client(
        "abort.mjs",
        r#"
import http from "node:http";
import {once} from "node:events";
import assert from "node:assert/strict";
const guard = setTimeout(() => process.exit(2), 12000);
let notify, hits = 0;
const server = http.createServer((req,res) => {
  hits++;
  if (req.url === "/stream") res.write("headers");
  if (req.url === "/success") res.end("ok");
  if (req.url === "/wait") notify();
});
server.listen(0,"127.0.0.1");
await once(server,"listening");
const base = "http://127.0.0.1:" + server.address().port;
async function rejected(job, reason) {
  try { await job; }
  catch (err) { assert.equal(err,reason); return; }
  assert.fail("expected cancellation");
}
try {
  for (const reason of [new Error("stop"),{id:42},"quit",0,false,null,Symbol("abort")]) {
    const signal = AbortSignal.abort(reason);
    await rejected(fetch(base+"/pre", {signal}), reason);
  }
  const order = [];
  const pre = fetch(base+"/pre", {signal:AbortSignal.abort("cancel")}).catch(x=>order.push(x));
  const turn = Promise.resolve().then(()=>order.push(1)).then(()=>order.push(2));
  await Promise.all([pre,turn]);
  assert.deepEqual(order,[1,"cancel",2]);
  assert.equal(hits,0);
  const ac = new AbortController(), reason = {stage:"headers"};
  const req = new Request(base+"/wait",{signal:ac.signal});
  const started = new Promise(resolve => { notify = resolve; });
  const pending = fetch(req);
  await started;
  ac.abort(reason);
  ac.abort("second");
  await rejected(pending,reason);
  const deadline = AbortSignal.timeout(5);
  const timed = fetch(base+"/slow",{signal:deadline});
  await assert.rejects(timed,e => e === deadline.reason && e.name === "TimeoutError");

  const bodyController = new AbortController();
  const response = await fetch(base+"/stream",{signal:bodyController.signal});
  const reader = response.body.getReader();
  assert.equal((await reader.read()).done,false);
  const bodyError = new Error("body");
  const closed = rejected(reader.closed,bodyError);
  const read = rejected(reader.read(),bodyError);
  bodyController.abort(bodyError);
  await Promise.all([read,closed]);
  const late = new AbortController();
  const ok = await fetch(base+"/success",{signal:late.signal});
  assert.equal(await ok.text(),"ok");
  late.abort("late");
  console.log("ok");
} finally {
  clearTimeout(guard);
  server.close();
  server.closeAllConnections();
}
"#,
        "ok\n",
    );
}

#[test]
fn fetch_uploads_release_pending_reads_and_preserve_errors() {
    check_http_client(
        "upload.mjs",
        r#"
import http from 'node:http';
import { once } from 'node:events';
import assert from 'node:assert/strict';

const watchdog = setTimeout(() => { throw Error("upload did not settle"); }, 12000);
let observed;
const server = http.createServer((req,res) => {
  req.on("error", () => {});
  req.once("data", () => {
    if (req.url === "/wait") observed();
    if (req.url === "/early") res.end("ready");
  });
  req.on("end", () => { if (req.url === "/length") res.end("done"); });
  req.resume();
});
server.listen(0,"127.0.0.1");
await once(server,"listening");
const base = "http://127.0.0.1:" + server.address().port;
const post = body => ({method:"POST",duplex:"half",body});
try {
  for (const path of ["/pre","/wait","/early"]) {
    const ac = new AbortController();
    if (path === "/pre") ac.abort();
    const started = new Promise(resolve => { observed = resolve; });
    let cancelled = 0, notify, cancellation;
    const stopped = new Promise(resolve => { notify = resolve; });
    const stream = new ReadableStream({
      start(c) { c.enqueue(new Uint8Array([42])); },
      cancel(reason) { cancelled++; cancellation = reason; notify(); }
    });
    const p = fetch(base + path,{...post(stream),signal:ac.signal});
    if (path === "/wait") await started;
    if (path === "/early") assert.equal(await (await p).text(),"ready");
    ac.abort();
    if (path !== "/early")
      await assert.rejects(p,e => e === ac.signal.reason && e.name === "AbortError");
    await stopped;
    if (path !== "/early") assert.equal(cancellation,ac.signal.reason);
    assert.equal(cancelled,1);
    assert.equal(stream.locked,false);
  }
  const error = new Error("source failed");
  const bad = new ReadableStream({pull(c) { c.error(error); }});
  await assert.rejects(fetch(base,post(bad)),e => e instanceof TypeError && e.cause === error);
  const send = value => fetch(base + "/length",{
    ...post(new ReadableStream({start(c) { c.enqueue(value); c.close(); }})),
    headers:{"content-length":"2"}
  });
  await assert.rejects(send("x"), TypeError);
  await assert.rejects(send("xxx"), TypeError);
  assert.equal(await (await send("42")).text(),"done");
  console.log("ok");
} finally {
  clearTimeout(watchdog);
  server.close();
}
"#,
        "ok\n",
    );
}

#[test]
fn fetch_uploads_forward_a_file_through_an_incoming_request() {
    check_http_client(
        "upload.mjs",
        r#"
import fs from "node:fs";
import http from "node:http";
import assert from "node:assert/strict";
import { once } from "node:events";
const content=Buffer.alloc(524311,65);
content[0]=42;
content[131072]=0;
content[524310]=255;
fs.writeFileSync('stream.input',content);
const watchdog=setTimeout(()=>{throw Error("proxy stalled")},15000);
const server=http.createServer(async (req,res)=>{
  if (req.url==='/forward') {
    const remote=await fetch(base+'/receive',{method:"PUT",duplex:"half",body:req});
    res.end(await remote.text());
    return;
  }
  const parts=[];
  for await (const chunk of req) parts.push(chunk);
  res.end(Buffer.concat(parts).equals(content) ? "intact" : "bad");
});
server.listen(0,"127.0.0.1");
await once(server,'listening');
const base="http://127.0.0.1:"+server.address().port;
try {
 const r=await fetch(base+"/forward",{method:"POST",duplex:"half",body:fs.createReadStream("stream.input",{highWaterMark:16381})});
 assert.equal(await r.text(),"intact");
 console.log("ok")
} finally {
 clearTimeout(watchdog);
 fs.unlinkSync("stream.input");
 server.close()
}
"#,
        "ok\n",
    );
}

// @ref LLP 0019.003#3-built-in-identity-and-discovery — adapters may replace
// globals while the host still uses its original constructors and brands.
#[test]
fn replace_fetch_globals_without_replacing_native_types() {
    check_http_client(
        "bindings.mjs",
        r#"
import assert from "node:assert/strict";
import http from "node:http";
import {once} from "node:events";
import buffer from "node:buffer";
import {blob} from "node:stream/consumers";

const original = {Request, Response, Headers, Blob, File, FormData, WebSocket, MessageEvent, CloseEvent};
class Mock { constructor() { throw Error("internal call to a replacement constructor"); } }
for (const [key, value] of Object.entries(original)) {
  const desc = Object.getOwnPropertyDescriptor(globalThis, key);
  assert.ok(desc.writable && desc.configurable && !desc.enumerable, key);
  const core = key === "Headers" ? Object.getPrototypeOf(value) : value;
  assert.ok(Object.isFrozen(core) && Object.isFrozen(core.prototype), key);
  if (key === "Headers") assert.equal(Object.getPrototypeOf(value.prototype), core.prototype);
  Object.defineProperty(globalThis, key, {value: Mock});
  assert.equal(globalThis[key], Mock);
}
assert.equal(buffer.Blob, original.Blob);
assert.equal(buffer.File, original.File);
assert.ok((await blob(["a", "b"])) instanceof original.Blob);
const body = new original.FormData();
body.append("name", "ibex");
const req = new original.Request("http://localhost/", {method:"POST", body});
assert.ok(req.headers instanceof original.Headers);
assert.equal((await req.formData()).get("name"), "ibex");
assert.equal(await original.Response.json(42).json(), 42);
const server = http.createServer((req, res) => res.end("ok"));
server.listen(0, "127.0.0.1");
await once(server, "listening");
try {
  const res = await fetch("http://127.0.0.1:" + server.address().port);
  assert.ok(res instanceof original.Response && res.headers instanceof original.Headers);
  const data = await res.blob();
  assert.ok(data instanceof original.Blob);
  assert.equal(await data.text(), "ok");
} finally {
  server.close();
}
for (const [key, value] of Object.entries(original)) {
  assert.ok(delete globalThis[key]);
  globalThis[key] = value;
}
assert.equal(Request, original.Request);
// A socket interceptor records case by wrapping the public mutators.
const hook = Symbol("hook");
const names = [];
const append = Headers.prototype.append;
Object.defineProperty(Headers,hook,{value:append,configurable:true});
Headers.prototype.append = function(name,value) {
  names.push(name);
  return Headers[hook].call(this,name,value);
};
class Custom extends Headers {}
const wrapped = new Custom();
wrapped.append("X-Custom","ok");
const other = new Response(null,{headers:wrapped}).headers;
assert.equal(other.get("x-custom"),"ok");
assert.ok(other instanceof Headers && !(other instanceof Custom));
assert.ok(wrapped instanceof Custom && wrapped instanceof Headers);
assert.deepEqual(names,["X-Custom"]);
Headers.prototype.append = Headers[hook];
assert.ok(delete Headers[hook]);
console.log("ok");
"#,
        "ok\n",
    );
}

// @ref LLP 0019.003#52-http-client — intercept a request on a custom
// socket. Use only application buffers, without a native connection.
#[test]
fn http_parser_socket_interception() {
    check_http_client(
        "parser.mjs",
        r#"
import {HTTPParser as P, methods} from "node:_http_common";
import http from "node:http";
import net from "node:net";
import {once} from "node:events";
import assert from "node:assert/strict";
assert.equal(P,process.getBuiltinModule("_http_common").HTTPParser);
assert.deepEqual(methods.slice().sort(),http.METHODS);
const parser = new P();
parser.initialize(P.REQUEST,{});
const log = [];
parser[P.kOnHeadersComplete] = function(major,minor,headers,id,path) {
  assert.equal(this,parser);
  log.push([methods[id],path]);
};
parser[P.kOnBody] = chunk => log.push(chunk.toString());
parser[P.kOnMessageComplete] = () => log.push("end");
class Adapter extends net.Socket {
  write(data,encoding,cb) {
    if (typeof encoding === "function") cb = encoding;
    const bytes = Buffer.from(data,typeof encoding === "string" ? encoding : undefined);
    for (const piece of [bytes.subarray(0,1),bytes.subarray(1)])
      assert.equal(parser.execute(piece),piece.length);
    if (cb) process.nextTick(cb);
    if (log.at(-1) === "end") setImmediate(() => {
      this.push("HTTP/1.1 201 Created\r\nContent-Length: 2\r\n\r\n");
      this.push(Buffer.from("ok"));
      this.push(null);
    });
    return true;
  }
}
const req = http.request("http://localhost/a",{method:"POST",createConnection:()=>new Adapter()});
const response = once(req,"response");
req.end("abc");
const [res] = await response;
let body = "";
for await (const chunk of res) body += chunk;
assert.equal(res.statusCode,201);
assert.equal(body,"ok");
assert.deepEqual(log,[["POST","/a"],"abc","end"]);
parser.initialize(P.REQUEST,{});
const next = Buffer.from("GET / HTTP/1.1\r\n\r\nBAD / HTTP/1.1\r\n\r\n");
const error = parser.execute(next);
assert.equal(error.code,"HPE_INVALID_METHOD");
assert.equal(error.bytesParsed,next.indexOf("BAD")+1);
assert.deepEqual(log.slice(-2),[["GET","/"],"end"]);
parser.initialize(P.REQUEST,{});
const close = Buffer.from("GET / HTTP/1.1\r\nConnection: close\r\n\r\n");
assert.equal(parser.execute(close),close.length);
assert.equal(parser.execute(next).code,"HPE_CLOSED_CONNECTION");
parser.initialize(P.REQUEST,{});
const start = Buffer.from("POST / HTTP/1.1\r\nContent-Length: 1\r\n");
assert.equal(parser.execute(start),start.length);
const duplicate = parser.execute(Buffer.from("Content-Length: 2\r\n\r\n"));
assert.equal(duplicate.code,"HPE_UNEXPECTED_CONTENT_LENGTH");
assert.equal(duplicate.bytesParsed,"Content-Length: ".length);
parser.close();
console.log("ok");
"#,
        "ok\n",
    );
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

// @ref LLP 0019.003#52-http-client — check for a still-attached parser on
// response close, then make sure an idle connection rejects new bytes.
#[test]
fn chunked_response_releases_parser_and_discards_idle_input() {
    check_http_client(
        "idle.mjs",
        r#"
import assert from "node:assert/strict";
import http from "node:http";
import net from "node:net";
import {once} from "node:events";
const timer = setTimeout(() => process.exit(2), 5000);
const agent = new http.Agent({keepAlive:true, maxSockets:1});
let peer, truncate = false;
const server = net.createServer(socket => {
  peer = socket;
  socket.once("data", () => {
    const start = "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: keep-alive\r\n\r\n2\r\nok\r\n";
    if (truncate) socket.end(start + "3\r\nx");
    else socket.write(start + "0\r\n\r\n");
  });
});
server.listen(0, "127.0.0.1");
await once(server, "listening");
const req = http.get({host:"127.0.0.1", port:server.address().port, agent});
const [res] = await once(req, "response");
const socket = req.socket;
let body = "";
const closed = once(res, "close"), free = once(socket, "free");
res.on("data", chunk => body += chunk);
await closed;
assert.equal(body, "ok");
assert.equal(socket.listenerCount("data"), 0);
await free;
assert.equal(socket.destroyed, false);
assert.equal(socket.parser, null);
assert.equal(socket.listenerCount("readable"), 0);
assert.equal(socket.listenerCount("data"), 0);
const discarded = once(socket, "close");
peer.write("idle input");
await discarded;
assert.deepEqual(Object.keys(agent.freeSockets), []);
truncate = true;
await new Promise((resolve, reject) => {
  const bad = http.get({host:"127.0.0.1", port:server.address().port, agent}, response => {
    let failure;
    response.on("error", err => { failure = err.code; });
    response.on("close", () => {
      assert.equal(failure, "ECONNRESET");
      assert.ok(response.aborted && !response.complete);
      assert.ok(bad.socket.listenerCount("data") > 0);
      resolve();
    });
    response.resume();
  });
  bad.on("error", reject);
});
agent.destroy();
server.close();
clearTimeout(timer);
console.log("ok");
"#,
        "ok\n",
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
    assert.equal(socket.listenerCount("end"), 2);
    res.resume();
    socket.once("free", () => {
      if (!socket.destroyed) assert.equal(socket.listenerCount("end"), 1);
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

// @ref LLP 0019.003#52-http-client — compare the source and packaged hosts.
#[test]
fn agent_handoffs_and_cancelled_requests_preserve_pool_and_context() {
    check_http_client(
        "pool.mjs",
        r#"
import assert from 'node:assert/strict';
import http from 'node:http';
import agentModule, {Agent} from 'node:_http_agent';
import {createRequire} from 'node:module';
import {once} from 'node:events';
import {AsyncLocalStorage} from 'node:async_hooks';
const guard = setTimeout(() => process.exit(2), 6000);
assert.equal(Agent, http.Agent);
assert.equal(createRequire(import.meta.url)('_http_agent'),agentModule);
const saved = http.globalAgent;
const marker = new Error('factory failure');
const store = new AsyncLocalStorage();
let attempts=0, opens=0, removals=0;
class Pool extends Agent {
  createSocket(req,opts,cb) {
    attempts++;
    if (req.path === '/bad') return cb(marker);
    super.createSocket(req,opts,cb);
  }
  removeSocket(socket,opts) {
    removals++;
    super.removeSocket(socket,opts);
  }
  createConnection(opts,cb) {
    opens++;
    assert.equal(opts.keepAliveInitialDelay,Infinity);
    return super.createConnection(opts,cb);
  }
}
const pool = new Pool({keepAlive:true,keepAliveMsecs:Infinity,maxSockets:1});
http.globalAgent = pool;
assert.equal(agentModule.globalAgent,pool);
agentModule.globalAgent = saved;
assert.equal(http.globalAgent,saved);
const seen=[];
const server=http.createServer((req,res)=>{seen.push(req.url);res.end('ok')});
server.listen(0,'127.0.0.1');
await once(server,'listening');
const options={host:'127.0.0.1',port:server.address().port,agent:pool};
const failed=http.get({...options,path:'/bad'});
const [failure]=await once(failed,'error');
assert.equal(failure,marker);
for(let i=0;i<4;i++) {
  const req=http.get({...options,path:'/unused'});
  req.on('error',err=>assert.equal(err.code,'ECONNRESET'));
  req.destroy();
  await new Promise(resolve=>req.once('close',resolve));
}
const replies=await Promise.all(['/one','/two','/three'].map(path=>store.run(path,()=>new Promise((resolve,reject)=>{
  const req=http.get({...options,path},res=>{
    const socket=res.socket;
    res.on('end',()=>{
      assert.equal(store.getStore(),path);
      assert.equal(req.destroyed,true);
      assert.equal(res.socket,null);
      req.setTimeout(0);
      assert.equal(socket.listenerCount('timeout'),1);
      res.destroy();
      resolve(req.reusedSocket);
    });
    res.resume();
  });
  req.on('error',reject);
}))));
assert.deepEqual(seen,['/one','/two','/three']);
assert.deepEqual(replies,[true,false,false]);
assert.equal(attempts,2);
assert.equal(opens,1);
assert.ok(removals>0);
assert.equal(Object.keys(pool.requests).length,0);
pool.destroy();
await new Promise(resolve=>server.close(resolve));
clearTimeout(guard);
console.log("pool ok");
"#,
        "pool ok\n",
    );
}

// @ref LLP 0019.003#52-http-client — compare the source and packaged hosts.
#[test]
fn async_agent_connectors_count_only_returned_sockets() {
    check_http_client(
        "connectors.mjs",
        r#"
import http from 'node:http';
import net from 'node:net';
import assert from 'node:assert/strict';
import {once} from 'node:events';
const guard = setTimeout(() => process.exit(2),6000);
const server = http.createServer((req,res) => res.end('ok'));
server.listen(0,'127.0.0.1');
await once(server,'listening');
const agent = new http.Agent({maxSockets:1,keepAlive:true});
const pending = [], marker = new Error('async failure');
agent.createConnection = (opts,cb) => { pending.push({opts,cb}); };
const options = {agent,host:'127.0.0.1',port:server.address().port};
const results = [0,1,2,3].map(i => new Promise((resolve,reject) => {
  const req = http.get(options,res => {
    res.on('end',() => resolve(i));
    res.resume();
  });
  req.on('error',err => err === marker ? resolve('error') : reject(err));
}));
assert.equal(agent.totalSocketCount,0);
assert.equal(pending.length,4);
pending.shift().cb(marker);
let freed = 0;
const released = new Promise(resolve => agent.on('free',() => {
  if (++freed === 3) resolve();
}));
for (const {opts,cb} of pending) cb(null,net.connect(opts));
assert.equal(agent.totalSocketCount,3);
assert.deepEqual(await Promise.all(results),['error',1,2,3]);
await released;
assert.equal(Object.values(agent.freeSockets).flat().length,1);
agent.destroy();
server.close();
clearTimeout(guard);
console.log('released');
"#,
        "released\n",
    );
}

// @ref LLP 0019.003#52-http-client — compare the source and packaged hosts.
#[test]
fn fragmented_http_09_status_line_preserves_fields_and_body() {
    check_http_client(
        "legacy.mjs",
        r#"
import assert from 'node:assert/strict';
import {once} from 'node:events';
import net from 'node:net';
import http from 'node:http';
const guard = setTimeout(() => process.exit(2),6000);
const server = net.createServer(socket => socket.once('data',() => {
  socket.write('HTTP/0');
  setImmediate(() => socket.end('.9 200 OK\r\nX-Field: yes\r\n\r\nbody'));
}));
server.listen(0,'127.0.0.1');
await once(server,'listening');
const req = http.get({host:'127.0.0.1',port:server.address().port});
const [res] = await once(req,'response');
let body = '';
res.on('data',data => body += data);
await once(res,'end');
assert.equal(req.shouldKeepAlive,false);
assert.deepEqual([res.httpVersion,res.httpVersionMajor,res.httpVersionMinor],['0.9',0,9]);
assert.equal(res.statusCode,200);
assert.equal(res.headers['x-field'],'yes');
assert.equal(body,'body');
server.close();
clearTimeout(guard);
console.log('legacy ok');
"#,
        "legacy ok\n",
    );
}

// @ref LLP 0019.003#51-duplex-tcp — socket options on a connected peer
#[test]
fn socket_options_preserve_peer_reset() {
    check_http_client(
        "reset.cjs",
        r#"
const net = require('node:net');
const assert = require('node:assert/strict');
let peer, client, connected = false;
function reset() {
  if (!peer || !connected) return;
  client.once('close', () => {
    assert.equal(peer.destroyed, false);
    assert.equal(peer.setNoDelay(), peer);
    assert.equal(peer.setKeepAlive(true,1000), peer);
    assert.equal(peer.setKeepAlive(false), peer);
    assert.equal(peer.setNoDelay(false), peer);
    peer.resume();
  });
  client.resetAndDestroy();
}
const server = net.createServer({pauseOnConnect:true}, socket => {
  peer = socket;
  const errors = [];
  peer.on('error', err => errors.push(err.code));
  peer.on('close', () => {
    assert.deepEqual(errors,['ECONNRESET']);
    server.close(() => console.log('ok'));
  });
  reset();
});
server.listen(0,'127.0.0.1', () => {
  client = net.connect(server.address().port,'127.0.0.1', () => {
    connected = true;
    reset();
  });
});
"#,
        "ok\n",
    );
}

// @ref LLP 0019.003#51-duplex-tcp — socket options on a connected peer
#[test]
fn socket_options_forward_keepalive_changes_once() {
    check_http_client(
        "option.cjs",
        r#"
const net = require('node:net');
const assert = require('node:assert/strict');
const server = net.createServer(peer => {
  const calls = [];
  const handle = peer._handle;
  const original = handle.setKeepAlive;
  handle.setKeepAlive = function(...args) {
    calls.push(args);
    return original.apply(this, args);
  };
  assert.equal(peer.setKeepAlive({enable:true, initialDelay:5900, interval:10999, count:9}), peer);
  peer.setKeepAlive(true, 5000, 10000, 9);
  peer.setKeepAlive(true, 5000, 10000, 7);
  peer.setKeepAlive(true, 5000);
  assert.deepEqual(calls, [
    [true, 5, 10, 9],
    [true, 5, 10, 7],
    [true, 5, undefined, undefined],
  ]);
  peer.end();
});
server.listen(0, '127.0.0.1', () => {
  const client = net.connect(server.address().port, '127.0.0.1');
  client.on('close', () => server.close(() => console.log('ok')));
  client.resume();
});
"#,
        "ok\n",
    );
}
