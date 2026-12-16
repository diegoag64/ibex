//! @ref LLP 0019.003#5-http-server — status lines and headers over HTTP/1.
use super::check_http_client;

// @ref LLP 0019.003#5-http-server — let the first bytes reach a peer
// that has to act before end(). Check callbacks independently of TCP reads.
#[test]
fn first_chunked_writes_release_on_end_tick_or_explicit_flush() {
    check_http_client(
        "batch.cjs",
        r#"const http = require('node:http'), assert = require('node:assert/strict');
const guard = setTimeout(()=>process.exit(2),8000);
const agent = new http.Agent({keepAlive:true,maxSockets:1});
let resume, peer;
const calls = [];
const server = http.createServer({highWaterMark:32},(req,res)=>{
  peer ??= req.socket;
  assert.equal(req.socket,peer);
  if (req.url === '/head') {
    res.flushHeaders();
    resume = () => res.end('head');
    return;
  }
  const now = req.url === '/now';
  const events = [];
  calls.push(events);
  res.once('drain',()=>events.push('drain'));
  res.once('finish',()=>{
    assert.equal(res.socket,null);
    events.push('finish');
  });
  function wrote(label,err) {
    assert.ifError(err);
    assert.equal(res.writableLength,0);
    events.push(label);
  }
  assert.equal(res.write('a',err=>wrote('a',err)),false);
  assert.equal(res.writableCorked,0);
  assert.equal(peer.writableCorked,1);
  process.nextTick(()=>{
    assert.equal(peer.writableCorked,0);
    assert.equal(res.writableLength,0);
    events.push('tick');
  });
  res.write('b',err=>wrote('b',err));
  function done() {
    res.addTrailers({'X-Count':'3'});
    res.end('c',()=>events.push('end'));
    assert.equal(res.writableLength,0);
    assert.equal(peer.writableCorked,0);
  }
  if (now) done();
  else resume = done;
});
server.listen(0,'127.0.0.1',async()=>{
  for(const path of ['/now','/wait','/head']) await new Promise(resolve=>{
    http.get({agent,host:'127.0.0.1',port:server.address().port,path},res=>{
      if (path === '/head') resume();
      let body = '';
      res.on('data',chunk=>{
        body += chunk;
        if (path === '/wait' && body==='ab') resume();
      });
      res.on('end',()=>{
        assert.equal(body,path==='/head'?'head':'abc');
        if (path!=='/head') assert.equal(res.trailers['x-count'],'3');
        resolve();
      });
    });
  });
  assert.deepEqual(calls,[['tick','a','b','end','finish'],['tick','drain','a','b','end','finish']]);
  agent.destroy();
  server.close(()=>{clearTimeout(guard);console.log('ok')});
});
"#,
        "ok\n",
    );
}

// @ref LLP 0019.003#5-http-server — an unused request must finish on
// a persistent socket even if the application never attaches a reader.
#[test]
fn request_cleanup_preserves_reader_demand_and_socket_reuse() {
    check_http_client(
        "cleanup.cjs",
        r#"const assert = require('node:assert/strict');
const http = require('node:http');
const guard = setTimeout(()=>process.exit(2),10000);
const agent = new http.Agent({keepAlive:true,maxSockets:1});
const events = [];
let socket;
const server = http.createServer({highWaterMark:8192},(req,res)=>{
  socket ??= req.socket;
  assert.equal(req.socket,socket);
  assert.throws(()=>socket.setEncoding('utf8'),{code:'ERR_HTTP_SOCKET_ENCODING'});
  const log = [];
  events.push(log);
  req.on('end',()=>{
    assert.equal(req.destroyed,false);
    assert.equal(req.complete,true);
    log.push('end');
  });
  req.on('close',()=>{
    assert.equal(req.destroyed,true);
    assert.equal(req.signal.aborted,false);
    log.push('close');
  });
  res.on('finish',()=>log.push('finish'));
  res.on('close',()=>log.push('reply'));
  if (req.url==='/pause') {
    req.pause();
    req.on('data',assert.fail);
    socket.once('pause',()=>{
      assert(req.readableLength>=req.readableHighWaterMark);
      res.end('ok');
    });
  } else if (req.url==='/read') {
    req.resume();
    req.on('close',()=>res.end('ok'));
  } else res.end('ok');
});
server.listen(0,'127.0.0.1',async()=>{
  for (const path of ['/empty','/pause','/read','/empty']) {
    const method = path==='/pause' ? 'POST' : 'GET';
    await new Promise((resolve,reject)=>{
      const options = {host:'127.0.0.1',port:server.address().port,path,method,agent};
      const request = http.request(options,res=>{
        res.resume();
        res.once('end',resolve);
      });
      request.once('error',reject);
      request.end(method==='POST' ? Buffer.alloc(160000) : undefined);
    });
  }
  const ignored = ['finish','reply','end','close'];
  assert.deepEqual(events,[ignored,ignored,['end','close','finish','reply'],ignored]);
  agent.destroy();
  server.close(()=>{clearTimeout(guard);console.log('ok')});
});"#,
        "ok\n",
    );
}

// @ref LLP 0019.003#52-http-client — custom connectors can lend the
// same Duplex again from the first response's end listener.
#[test]
fn custom_client_releases_the_parser_and_both_stream_ends() {
    check_http_client(
        "reuse.cjs",
        r#"const assert = require('node:assert/strict');
const http = require('node:http');
const {duplexPair} = require('node:stream');
const [client,peer] = duplexPair();
const events = [];
for (const socket of [client,peer]) socket.once('end',()=>events.push('end'));
client.on('free',()=>events.push('free'));
const server = http.createServer((req,res)=>res.end(req.url));
server.emit('connection',peer);
function request(path,keep) {
  const headers = {Connection:keep?'keep-alive':'close'};
  const req = http.request({createConnection:()=>client,headers,path},res=>{
    let text = '';
    res.on('data',chunk=>text+=chunk);
    res.on('end',()=>{
      assert.equal(text,path);
      assert.equal(req.outputSize,0);
      assert.equal(req.outputData.length,0);
      if (keep) {
        assert.equal(req.destroyed,true);
        assert.equal(res.socket,null);
        assert.equal(client.parser,null);
        request('/second',false);
      }
    });
  });
  req.shouldKeepAlive = keep;
  req.end();
  assert(req.outputSize>0);
  assert(req.outputData.length>0);
}
request('/first',true);
process.on('exit',()=>assert.deepEqual(events,['free','end','end']));
"#,
        "",
    );
}

// @ref LLP 0019.003#5-http-server — destroying a response before
// the bodyless request's completion tick must preserve read-ahead.
#[test]
fn abort_in_a_pipeline_keeps_the_buffered_requests() {
    check_http_client(
        "abort-pipeline.cjs",
        r#"const assert = require('node:assert/strict');
const http = require('node:http');
const net = require('node:net');
const guard = setTimeout(()=>process.exit(2),3000);
const seen = [];
const server = http.createServer((req,res)=>{
  seen.push(req.url);
  if (req.url==='/first') {
    res.write('wait');
    setImmediate(()=>res.end('done'));
  } else if (req.url==='/abort') {
    res.destroy();
  } else {
    assert.deepEqual(seen,['/first','/abort','/last']);
    res.end('end');
    server.close(()=>{clearTimeout(guard);console.log('ok')});
  }
});
server.listen(0,'127.0.0.1',()=>{
  const s = net.connect(server.address().port,'127.0.0.1');
  s.on('error',err=>assert.equal(err.code,'ECONNRESET'));
  s.resume();
  s.end(['first','abort','last'].map(path=>'GET /'+path+' HTTP/1.1\r\nHost: localhost\r\n\r\n').join(''));
});"#,
        "ok\n",
    );
}

#[test]
fn peer_eof_drains_completed_pipeline_replies_in_order() {
    check_http_client(
        "peer-end.cjs",
        r#"const assert = require('node:assert/strict');
const http = require('node:http');
const net = require('node:net');
setTimeout(() => { throw Error('timeout'); },10000).unref();
const body = 'abc'.repeat(16384);
let requests=0, ended=0, closed=0;
const server = http.createServer((req,res) => {
  requests++;
  res.once('close',() => closed++);
  if (req.url === '/wait') return;
  const send = () => {
    res.setHeader('Content-Length',body.length+1);
    res.write(req.url.slice(1));
    res.end(body);
  };
  if (+req.url.slice(1) % 2) process.nextTick(send);
  else send();
});
server.on('connection',socket => socket.once('end',() => {
  assert.equal(socket.readableEnded,true);
  assert.equal(socket.writableEnded,true);
  ended++;
}));
async function read(paths, late) {
  const wire = paths.map(p=>'GET /'+p+' HTTP/1.1\r\nHost: localhost\r\n\r\n').join('');
  const socket = net.connect(server.address().port,'127.0.0.1',()=>{
    if (late) socket.write(wire);
    else socket.end(wire);
  });
  let replies = '';
  for await (const chunk of socket) {
    replies += chunk;
    if (late && replies.endsWith(body)) socket.end();
  }
  return replies;
}
server.listen(0,'127.0.0.1',async () => {
  const burst = Array.from({length:35},(_,i)=>i%10);
  for (const paths of [[0],[1],[2],burst]) {
    let replies = await read(paths,paths[0]===2);
    for (const path of paths) {
      assert.match(replies,/^HTTP\/1.1 200 OK\r\n/);
      const i = replies.indexOf('\r\n\r\n') + 4;
      assert.equal(replies.slice(i,i+1+body.length),path+body);
      replies = replies.slice(i+1+body.length);
    }
    assert.equal(replies,'');
  }
  assert.equal(await read(['wait']),'');
  server.close(() => {
    assert.deepEqual([requests,ended,closed],[39,5,39]);
    console.log('drained');
  });
});
"#,
        "drained\n",
    );
}

#[test]
fn node_server_counts_request_fields_and_header_bytes_before_dispatch() {
    check_http_client(
        "server-limits.cjs",
        r#"const assert = require('node:assert/strict');
const http = require('node:http');
const net = require('node:net');
setTimeout(() => { throw Error('timeout'); },10000).unref();
assert.throws(() => http.createServer({maxHeaderSize:'1'}),{code:'ERR_INVALID_ARG_TYPE'});
assert.throws(() => http.createServer({maxHeaderSize:-1}),{code:'ERR_OUT_OF_RANGE'});
let seen = 0;
const server = http.createServer((req,res) => {
  seen++;
  if (req.headers['x-key']) {
    assert.equal(req.rawHeaders.length,2002);
    assert.deepEqual(req.rawHeaders.slice(-6),['X-Key','a','x-KEY','b','Connection','close']);
    assert.equal(req.headersDistinct['x-key'].length,999);
  }
  res.end('accepted');
});
assert.equal(server.maxHeadersCount,null);
assert.equal(server.maxHeaderSize,undefined);
const prefix = 'GET / HTTP/1.1\r\nHost: localhost\r\n';
const last = 'Connection: close\r\n\r\n';
async function send(text) {
  const socket = net.connect(server.address().port,'127.0.0.1',() => socket.write(text));
  let response = '';
  for await (const chunk of socket) response += chunk;
  return response;
}
server.listen(0,'127.0.0.1',async () => {
  const large = prefix + 'X-Key: a\r\n'.repeat(998) + 'x-KEY: b\r\n' + last;
  assert.match(await send(large),/^HTTP\/1.1 431 /);
  server.maxHeadersCount = 0;
  assert.match(await send(large),/accepted$/);
  const packet = prefix + 'X-Key: a\r\nx-KEY: b\r\n' + last;
  server.maxHeadersCount = 2;
  server.once('connection', () => { server.maxHeadersCount = 0; });
  server.once('clientError',(err,socket) => {
    assert.equal(err.code,'HPE_HEADER_OVERFLOW');
    assert.equal(err.reason,'Header overflow');
    assert.equal(err.bytesParsed,packet.indexOf('x-KEY:')+6);
    assert.equal(err.rawPacket.toString(),packet);
    socket.end('HTTP/1.1 431 Custom\r\nConnection: close\r\n\r\n');
  });
  assert.match(await send(packet),/^HTTP\/1.1 431 Custom/);
  // Target, Host and Connection contribute 1 + 13 + 15 bytes.
  server.maxHeaderSize = 29;
  assert.match(await send(prefix + last),/^HTTP\/1.1 431 /);
  server.maxHeaderSize = 30;
  assert.match(await send(prefix + last),/accepted$/);
  assert.equal(seen,2);
  server.close(() => console.log('request limits'));
});
"#,
        "request limits\n",
    );
}

#[test]
fn node_client_caps_visible_headers_separately_from_response_framing() {
    check_http_client(
        "client-limits.cjs",
        r#"const assert = require('node:assert/strict');
const http = require('node:http');
const net = require('node:net');
setTimeout(() => { throw Error('timeout'); },10000).unref();
let head;
const server = net.createServer(socket => {
  socket.once('data',() => socket.end(head));
});
function get(n, count, size) {
  return new Promise((resolve,reject) => {
    head = 'HTTP/1.1 200 OK\r\nX-A: a\r\n' + 'X-B: b\r\n'.repeat(n-2) + 'Content-Length: 3\r\n\r\nabc';
    const req = http.get({host:'127.0.0.1',port:server.address().port,agent:false,maxHeaderSize:size},res => {
      let body = '';
      res.on('data',chunk => body += chunk).on('end',() => {
        assert.equal(body,'abc');
        resolve(res);
      });
    });
    req.on('error',reject);
    req.maxHeadersCount = count;
  });
}
server.listen(0,'127.0.0.1',async () => {
  for (const n of [31,32,102]) {
    const res = await get(n,2);
    assert.equal(res.rawHeaders.length, n === 31 ? 62 : 4);
    assert.deepEqual(res.headers,{'x-a':'a','x-b':'b'});
    assert.deepEqual(res.headersDistinct['x-b'],['b']);
  }
  const large = await get(32,0);
  assert.equal(large.rawHeaders.length,64);
  assert.equal(large.headersDistinct['x-b'].length,30);
  // Reason, X-A and Content-Length contribute 2 + 4 + 15 bytes.
  await assert.rejects(get(2,1,21),err => {
    assert.equal(err.code,'HPE_HEADER_OVERFLOW');
    assert.equal(err.reason,'Header overflow');
    assert.equal(err.bytesParsed,head.indexOf('3\r\n') + 2);
    assert.equal(err.rawPacket.toString(),head);
    return true;
  });
  const limited = await get(2,1,22);
  assert.equal(limited.headers['content-length'],undefined);
  assert.equal(limited.rawHeaders[2],'Content-Length');
  assert.equal(limited.complete,true);
  server.close(() => console.log('response limits'));
});
"#,
        "response limits\n",
    );
}

#[test]
fn strict_content_length_and_correctable_writes() {
    check_http_client(
        "strict.cjs",
        r#"const assert = require('node:assert/strict');
const http = require('node:http');
const mismatch = {code:'ERR_HTTP_CONTENT_LENGTH_MISMATCH'};
async function text(stream) {
  const chunks = [];
  for await (const chunk of stream) chunks.push(chunk);
  return Buffer.concat(chunks).toString();
}
const server = http.createServer(async (req, res) => {
  assert.equal(res.strictContentLength,false);
  res.strictContentLength = true;
  if (req.url === '/empty') {
    res.writeHead(200, {'Content-Length':'0 '});
    return res.end();
  }
  if (req.url === '/prefix') {
    res.setHeader('content-length', 5);
    assert.throws(() => res.end('ab'), mismatch);
    return res.end('cde');
  }
  if (req.url === '/status') {
    res.writeHead(304, {'Content-Length':22});
    return res.end();
  }
  if (req.url === '/stream') {
    res.write('one');
    return res.end('two');
  }
  assert.equal(await text(req),'éabc');
  res.writeHead(200, {'Content-Length':'5'});
  res.write('é');
  assert.throws(() => res.write('1234'), { ...mismatch,
    message:"Response body's content-length of 6 byte(s) does not match the content-length of 5 byte(s) set in header" });
  assert.throws(() => res.end('12'),mismatch);
  assert.equal(res.writableEnded,false);
  res.end('616263','hex');
});
server.listen(0,async () => {
  const port = server.address().port;
  const response = await new Promise((resolve,reject) => {
    const req = http.request({port,method:'POST',headers:{'content-length':5}},resolve);
    req.on('error',reject);
    assert.equal(req.strictContentLength,false);
    req.strictContentLength = true;
    req.write('é');
    assert.throws(() => req.end(),mismatch);
    assert.throws(() => req.end('xy'),mismatch);
    assert.throws(() => req.write('four'),mismatch);
    req.end(new Uint8Array([97,98,99]));
  });
  assert.equal(await text(response),'éabc');
  for (const [path,want] of [['/prefix','abcde'],['/empty',''],['/status',''],['/stream','onetwo']]) {
    const res = await new Promise((ok,fail) => http.get({port,path},ok).on('error',fail));
    assert.equal(await text(res),want);
  }
  server.close(() => console.log('strict lengths'));
});
setTimeout(()=>{ throw Error('stalled') },8000).unref();
"#,
        "strict lengths\n",
    );
}

#[test]
fn socket_counts_http_framing_once_before_and_after_close() {
    check_http_client(
        "counters.cjs",
        r#"const assert = require('node:assert/strict');
const http = require('node:http');
const net = require('node:net');
const request = 'GET /metrics HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n';
let observed,closed,finished;
const server = http.createServer((req,res) => {
  const s = req.socket;
  assert.equal(s.bytesRead,request.length);
  assert.equal(s.bytesWritten,0);
  res.sendDate = false;
  res.writeProcessing();
  const interim = s.bytesWritten;
  assert.equal(interim,'HTTP/1.1 102 Processing\r\n\r\n'.length);
  res.cork();
  res.writeHead(200, { 'X-Result':'ok' });
  res.write('é');
  assert.equal(s.bytesWritten,interim + res._header.length + 7);
  res.uncork();
  res.addTrailers({Memo:'hi'});
  res.end('ok',()=>{finished=s.bytesWritten});
  s.on('close',()=>{closed=[s.bytesRead,s.bytesWritten]});
});
server.on('connection',socket=>{
  socket.on('data',()=>{observed=socket.bytesRead});
});
server.listen(0, () => {
  let bytes=0;
  const socket=net.connect(server.address().port,()=>socket.write(request));
  socket.on('data',part=>{bytes+=part.length});
  socket.on('end',()=>server.close(()=>{
    assert.equal(finished,bytes);
    assert.equal(observed,request.length);
    assert.deepEqual(closed,[request.length,bytes]);
    console.log('counted',bytes);
  }));
});
setTimeout(()=>{ throw Error('stalled') },8000).unref();
"#,
        "counted 136\n",
    );
}

#[test]
fn upgraded_socket_counts_the_handshake_and_read_ahead_once() {
    check_http_client(
        "upgrade-count.cjs",
        r#"const http = require('node:http');
const net = require('node:net');
const assert = require('node:assert/strict');
const request = 'GET / HTTP/1.1\r\nHost: localhost\r\nConnection: Upgrade\r\nUpgrade: echo\r\n\r\n';
const server = http.createServer();
server.on('upgrade',(req,socket,head)=>{
  assert.equal(socket.bytesRead,request.length + head.length);
  let received = head.toString();
  socket.on('data',chunk=>{
    received += chunk.toString();
    assert.equal(socket.bytesRead,request.length + received.length);
    if (received === 'helloecho') socket.end();
  });
  socket.write('ready');
});
server.listen(0,()=>{
  const socket=net.connect(server.address().port,()=>socket.write(request+'hello'));
  socket.once('data',()=>socket.write('echo'));
  socket.on('end',()=>server.close(()=>console.log('counted upgrade')));
});
setTimeout(()=>{throw Error('stalled')},8000).unref();
"#,
        "counted upgrade\n",
    );
}

#[test]
fn backlogged_writes_preserve_bytes_and_callback_order() {
    check_http_client(
        "burst.cjs",
        r#"const assert = require('node:assert/strict');
const http = require('node:http');
const chunks = 3072, size = 832;
const expected = Buffer.alloc(chunks * size);
for (let i=0; i<chunks; i++) expected.fill(i%251, i*size, (i+1)*size);
const callbacks = [];
let blocked = false;
const server=http.createServer((req,res)=>{
  const socket = req.socket;
  for (let i=0; i<chunks; i++) {
    const bytes = expected.subarray(i*size,(i+1)*size);
    const cb = i%512 === 0 ? () => callbacks.push(i) : undefined;
    if (!res.write(bytes,cb)) blocked = true;
  }
  assert(socket.bytesWritten > expected.length);
  res.end(()=>callbacks.push('end'));
});
server.listen(0,()=>{
  http.get({port:server.address().port},res=>{
    const data = [];
    res.on('data',part=>data.push(part));
    res.on('end',()=>{
      assert(Buffer.concat(data).equals(expected));
      assert(blocked);
      assert.deepEqual(callbacks,[0,512,1024,1536,2048,2560,'end']);
      server.close(()=>console.log('burst ok'));
    });
  });
});
setTimeout(()=>{ throw Error('stalled') },10000).unref();
"#,
        "burst ok\n",
    );
}

// @ref LLP 0019.003#4-scheduling — live endpoints include unreferenced listeners.
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn report_distinguishes_the_listener_and_both_sides_of_a_request() {
    check_http_client(
        "report.cjs",
        r#"const {report} = require("node:process");
const http = require("node:http");
const assert = require("node:assert/strict");
report.excludeNetwork = report.excludeEnv = true;
const server = http.createServer((req,res)=>{
  const port = server.address().port;
  server.unref();
  const sockets = report.getReport().libuv.filter(h=>h.type==="tcp");
  const listener = sockets.find(h=>h.localEndpoint?.port===port && !h.remoteEndpoint);
  assert.equal(listener.is_referenced,false);
  const outgoing = sockets.find(h=>h.remoteEndpoint?.port===port);
  assert.equal(outgoing.localEndpoint.port,req.socket.remotePort);
  assert.equal(outgoing.remoteEndpoint.ip4,"127.0.0.1");
  const incoming = sockets.find(h=>h.remoteEndpoint?.port===outgoing.localEndpoint.port);
  assert.equal(incoming.localEndpoint.port,port);
  server.ref();
  res.end("ok");
});
server.listen(0,"127.0.0.1",()=>{
  http.get({host:"127.0.0.1",port:server.address().port,agent:false},res=>{
    res.resume();
    res.on("end",()=>server.close(()=>console.log("ok")));
  });
});
"#,
        "ok\n",
    );
}

// @ref LLP 0019.003#5-http-server — An unframed GET write starts the next method.
#[test]
fn unfinished_get_pipeline_closes_both_ends() {
    check_http_client(
        "unfinished_get_pipeline_closes_both_ends.cjs",
        r#"const http = require("node:http");
const assert = require("node:assert/strict");
const {Readable,pipeline} = require("node:stream");
const guard = setTimeout(()=>{ throw Error("pipeline stalled") },5000);
let finished = 0;
function check() {
  if (++finished === 3) server.close(()=>{clearTimeout(guard);console.log("ok")});
}
const server = http.createServer((req,res) => {
  assert.equal(req.method,"GET");
  assert.equal(req.headers["content-length"],undefined);
  assert.equal(req.headers["transfer-encoding"],undefined);
  res.on("finish",()=>{throw Error("unfinished reply emitted finish")});
  pipeline(req,res,err=>{
    assert.equal(err?.code,"ERR_STREAM_PREMATURE_CLOSE");
    assert.equal(res.writableFinished,false);
    check();
  });
});
server.listen(0,"127.0.0.1",()=>{
  const req = http.request({host:"127.0.0.1",port:server.address().port});
  let sent = false;
  const src = new Readable({read(){
    if (!sent) { sent = true; this.push("hello"); }
  }});
  req.on("response",res=>{
    assert.equal(res.statusCode,400);
    res.resume();
    res.on("end",check);
  });
  pipeline(src,req,err=>{
    assert.equal(err?.code,"ERR_STREAM_PREMATURE_CLOSE");
    assert(src.destroyed);
    check();
  });
});
"#,
        "ok\n",
    );
}

// @ref LLP 0019.003#5-http-server — Keep the original socket available for a clientError reply.
#[test]
fn client_error_returns_the_socket_to_the_listener() {
    check_http_client(
        "client_error_returns_the_socket_to_the_listener.cjs",
        r#"const http = require("node:http");
const net = require("node:net");
const assert = require("node:assert/strict");
const guard = setTimeout(()=>{ throw Error("server stalled") },5000);
let socket, errors = 0;
const server = http.createServer(()=>{throw Error("invalid dispatch")});
server.on("connection",s=>{
  socket=s;
  s.on("error",()=>{ throw Error("unexpected error after clientError") });
});
server.on("clientError",(err,s)=>{
  assert.equal(s,socket);
  assert.equal(err.code,"HPE_INVALID_METHOD");
  assert.equal(err.bytesParsed,2);
  assert.equal(err.message,"Parse Error: Invalid method encountered");
  assert.equal(err.rawPacket.toString(),"GEX /\r\n");
  errors++;
  s.end("HTTP/1.1 400 Custom\r\nConnection: close\r\n\r\n");
});
server.listen(0,"127.0.0.1",()=>{
  const client = net.connect(server.address().port,"127.0.0.1",()=>client.end("GEX /\r\n"));
  let received = "";
  client.on("data",chunk=>{ received += chunk });
  client.on("end",()=>{
    assert.equal(errors,1);
    assert.equal(received,"HTTP/1.1 400 Custom\r\nConnection: close\r\n\r\n");
    server.close(()=>{clearTimeout(guard);console.log("ok")});
  });
});
"#,
        "ok\n",
    );
}

// @ref LLP 0019.003#5-http-server — Deliver a framework's reply before closing the socket.
#[test]
fn client_error_write_then_destroy_delivers_one_response() {
    check_http_client(
        "client_error_write_destroy.cjs",
        r#"const http = require("node:http");
const net = require("node:net");
const assert = require("node:assert/strict");
const guard = setTimeout(()=>{ throw Error("reply stalled") },5000);
const reply = "HTTP/1.1 400 Bad Request\r\nConnection: close\r\nContent-Length: 2\r\n\r\n{}";
let visits = 0, errors = 0, observed = 0;
const server = http.createServer((req,res)=>{ visits++; res.end("ready") });
server.on("connection",socket=>{
  if (errors % 2) socket.on("error",e=>{
    assert.equal(e.code,"HPE_INVALID_METHOD");
    observed++;
  });
});
server.on("clientError",(err,socket)=>{
  assert.equal(err.code,"HPE_INVALID_METHOD");
  errors++;
  socket.write(reply);
  socket.destroy(err);
});
function send(i) {
  const reused = i >= 4;
  let data = "", waiting = reused;
  const client = net.connect(server.address().port,"127.0.0.1",()=>{
    client.write(reused ? "GET / HTTP/1.1\r\nHost: localhost\r\n\r\n" : "GEX /\r\n");
  });
  client.on("data",chunk=>{
    data += chunk;
    if (waiting && data.endsWith("ready")) {
      waiting = false;
      data = "";
      client.write("GEX /\r\n");
    }
  });
  client.on("end",()=>{
    assert.equal(data,reply);
    if (i < 7) return send(i+1);
    server.close(()=>{
      assert.deepEqual([visits,errors,observed],[4,8,4]);
      clearTimeout(guard);
      console.log("ok");
    });
  });
}
server.listen(0,"127.0.0.1",()=>send(0));
"#,
        "ok\n",
    );
}

// @ref LLP 0019.003#5-http-server — An upload can contain blank lines and arbitrary bytes.
#[test]
fn pipeline_preserves_fixed_and_chunked_uploads() {
    check_http_client(
        "pipeline_preserves_fixed_and_chunked_uploads.cjs",
        r#"const http = require("node:http");
const net = require("node:net");
const assert = require("node:assert/strict");
const guard = setTimeout(()=>{ throw Error("incomplete exchange") },5000);
const data = "hello\r\n\r\npayload";
const seen = [];
const server = http.createServer((req,res)=>{
  let body = "";
  req.on("data",part=>{body+=part});
  req.on("end",()=>{
    assert.equal(body,req.method==="POST"?data:"");
    seen.push(req.url);
    res.end("ok");
  });
});
server.on("clientError",e=>{throw e});
server.listen(0,"127.0.0.1",()=>{
  const header = " HTTP/1.1\r\nHost: localhost\r\n";
  const a = "POST /a"+header+"Content-Length: "+data.length+"\r\n\r\n"+data;
  const b = "POST /b"+header+"Transfer-Encoding: chunked\r\n\r\n"+
    data.length.toString(16)+"\r\n"+data+"\r\n0\r\n\r\n";
  const c = "PROPFIND /c"+header+"Connection: close\r\n\r\n";
  const sock = net.connect(server.address().port,"127.0.0.1",()=>{
    sock.write(a+b+c);
  });
  let wire = "";
  sock.on("data",part=>{wire+=part});
  sock.on("end",()=>{
    assert.equal(wire.split("200 OK").length,4);
    assert.deepEqual(seen.sort(),["/a","/b","/c"]);
    server.close(()=>{clearTimeout(guard);console.log("ok")});
  });
});
"#,
        "ok\n",
    );
}

// @ref LLP 0019.003#41-file-io — Revalidate even on the next hop of a redirect.
#[test]
fn file_blob_redirects_reopen_the_original_ranges() {
    check_http_client(
        "file_redirect.mjs",
        r#"import assert from "node:assert/strict";
import { openAsBlob, writeFileSync, unlinkSync } from "node:fs";
import { once } from "node:events";
import http from "node:http";
const guard = setTimeout(()=>{ throw Error("redirect stalled") },15000);
const data = Buffer.alloc(256*1024+23,0x40);
data[123456] = 0xff;
writeFileSync("replay.bin",data);
const blob = await openAsBlob("replay.bin");
const form = new FormData();
form.append("title","upload");
form.append("file",blob.slice(17,-5),"a.bin");
let seen, changed = false;
const server = http.createServer((req,res) => {
  req.on("error",()=>{});
  if (req.url === "/early") {
    res.writeHead(307,{location:"/308"});
    res.end();
    req.resume();
    return;
  }
  const chunks = [];
  req.on("data",chunk=>chunks.push(chunk));
  req.on("end",()=>{
    const body = Buffer.concat(chunks);
    if (req.url === "/done") {
      if (req.method === "GET") {
        assert.equal(req.headers["content-type"],undefined);
        assert.equal(body.length,0);
      } else {
        assert.equal(req.method,"POST");
        assert(body.equals(seen));
      }
      res.end(req.method);
    } else {
      seen = body;
      if (req.url === "/change") {
        changed = true;
        writeFileSync("replay.bin","changed");
      }
      res.writeHead(changed ? 307 : +req.url.slice(1),{location:"/done"});
      res.end();
    }
  });
});
server.listen(0,"127.0.0.1");
await once(server,"listening");
const post = (route,body) => fetch("http://127.0.0.1:"+server.address().port+"/"+route,{method:"POST",body});
try {
  assert.equal(await (await post(302,blob)).text(),"GET");
  assert.equal(await (await post(307,blob)).text(),"POST");
  assert(seen.equals(data));
  assert.equal(await (await post("early",form)).text(),"POST");
  assert(seen.includes(data.subarray(17,-5)));
  await assert.rejects(post("change",blob),TypeError);
  assert(changed);
  console.log("ok");
} finally {
  unlinkSync("replay.bin");
  clearTimeout(guard);
  server.close();
}
"#,
        "ok\n",
    );
}

// @ref LLP 0019.003#41-file-io — Fetch streams file payloads with a known length.
#[test]
fn file_blob_uploads_include_multipart_framing() {
    check_http_client(
        "file_upload.mjs",
        r#"import assert from "node:assert/strict";
import { openAsBlob, writeFileSync, unlinkSync } from "node:fs";
import http from "node:http";
import { once } from "node:events";
const guard = setTimeout(() => {throw Error("upload stalled")},10000);
const src = Buffer.alloc(192*1024+3,65);
src[65535] = 255;
writeFileSync("part.bin",src);
const blob = await openAsBlob("part.bin",{type:"image/png"});
const form = new FormData();
form.append("a","before");
form.append("file",blob,"a.bin");
form.append("b","middle");
form.append("memory",new Blob(["hello"]),"m.txt");
form.append("file",blob.slice(-2),"b.bin");
const server = http.createServer((req,res) => {
  const chunks = [];
  req.on("data",chunk => chunks.push(chunk));
  req.on("end",() => {
    const bytes = Buffer.concat(chunks);
    assert.equal(req.headers["content-length"],String(bytes.length));
    res.setHeader("content-type",req.headers["content-type"]);
    res.end(bytes);
  });
});
server.listen(0,"127.0.0.1");
await once(server,"listening");
const url = "http://127.0.0.1:"+server.address().port;
try {
  const raw = await fetch(url,{method:"POST",body:blob});
  assert.equal(raw.headers.get("content-type"),"image/png");
  assert(Buffer.from(await raw.arrayBuffer()).equals(src));
  const req = new Request(url,{method:"POST",body:form});
  assert(!req.headers.has("content-length"));
  const copy = new Request(req.clone());
  const result = await (await fetch(copy)).formData();
  assert.equal(result.get("a"),"before");
  assert.equal(result.get("b"),"middle");
  assert.equal(await result.get("memory").text(),"hello");
  const [a,b] = result.getAll("file");
  assert.equal(a.name,"a.bin");
  assert.equal(a.type,"image/png");
  assert(Buffer.from(await a.arrayBuffer()).equals(src));
  assert.equal(await b.text(),"AA");
  assert.equal((await req.formData()).get("file").size,src.length);
  const pending = new Response(blob);
  unlinkSync("part.bin");
  await assert.rejects(pending.bytes(),{name:"NotReadableError"});
  console.log("ok");
} finally {
  server.close();
  clearTimeout(guard);
}
"#,
        "ok\n",
    );
}

// @ref LLP 0019.003#5-http-server — JS transports enter through the public connection event.
#[test]
fn duplex_queues_replies_in_order_and_respects_request_limits() {
    check_http_client(
        "duplex_queues_replies_in_order_and_respects_request_limits.cjs",
        r#"const {Duplex} = require('node:stream');
const http = require('node:http'), assert = require('node:assert/strict');
const guard = setTimeout(()=>{ throw Error('pipeline stalled') },5000);
let completed = 0;
for (const limit of [0,2]) {
  const total = 25, served = limit || total;
  const wire = [];
  const socket = new Duplex({
    read(){}, writableHighWaterMark:11,
    write(chunk,enc,done){wire.push(Buffer.from(chunk)); setImmediate(done)}
  });
  let calls = 0, dropped = 0, finished = 0;
  const server = http.createServer((req,res)=>{
    const i = calls++;
    assert.equal(req.url,'/'+i);
    assert.equal(req.socket,socket);
    assert.equal(req.socket.server,server);
    if (i === 0) assert.equal(res.socket,socket);
    if (i === 1) assert.equal(res.socket,null);
    res.sendDate = false;
    res.on('finish',()=>{assert(res.writableFinished); assert.equal(finished++,i)});
    res.setHeader('X-Seq',i);
    const reply = () => {
      if (i === total-1) {
        res.write('a');
        res.addTrailers({'X-End':'yes'});
        res.end('b');
      } else res.end('reply-'+i+'!');
    };
    if (i % 5 === 0) setImmediate(reply);
    else reply();
  });
  server.maxRequestsPerSocket = limit;
  server.once('connection',s=>assert.equal(s.server,server));
  server.on('dropRequest',(req,s)=>{assert.equal(s,socket);assert.equal(req.url,'/'+(served+dropped++))});
  socket.once('finish',()=>{
    const text = Buffer.concat(wire).toString('latin1');
    assert.equal(calls,served);
    assert.equal(finished,served);
    assert.equal(dropped,total-served);
    const replies = text.split('HTTP/1.1 ').slice(1);
    assert.equal(replies.length,total);
    for (let i=0; i<total; i++) {
      if (i>=served) assert(replies[i].startsWith('503 '));
      else {
        assert(replies[i].startsWith('200 OK\r\nX-Seq: '+i+'\r\n'));
        if (i<total-1) assert(replies[i].endsWith('\r\n\r\nreply-'+i+'!'));
      }
    }
    if (!limit) assert(text.endsWith('\r\n\r\n1\r\na\r\n1\r\nb\r\n0\r\nX-End: yes\r\n\r\n'));
    socket.destroy();
    if (++completed === 2) {clearTimeout(guard); console.log('ok')}
  });
  assert(server.emit('connection',socket));
  assert.equal(server.listening,false);
  socket.push(Array.from({length:total},(_,i)=>'GET /'+i+' HTTP/1.1\r\nHost: test\r\n'+
    (i===total-1 ? 'Connection: close\r\n' : '')+'\r\n').join(''));
}"#,
        "ok\n",
    );
}

#[test]
fn duplex_streams_a_fragmented_upload_with_continue_and_trailers() {
    check_http_client(
        "duplex_streams_a_fragmented_upload_with_continue_and_trailers.cjs",
        r#"const http = require('node:http'), {Duplex} = require('node:stream');
const assert = require('node:assert/strict'), {subscribe} = require('node:diagnostics_channel');
const chunks = Array.from({length:17},(_,i)=>Buffer.alloc(7151+i,i));
const body = Buffer.concat(chunks);
const wire = Buffer.concat([
  Buffer.from('POST /echo HTTP/1.1\r\nHost: test\r\nX-ID: a\r\nx-id: b\r\nTransfer-Encoding: chunked\r\n'+
    'Expect: 100-continue\r\nConnection: close\r\n\r\n'),
  ...chunks.flatMap(c=>[Buffer.from(c.length.toString(16)+'\r\n'),c,Buffer.from('\r\n')]),
  Buffer.from('0\r\nx-final: ok\r\n\r\n')]);
let offset = 0;
const guard = setTimeout(()=>{throw Error('upload stalled')},5000);
const output = [], events = [];
const socket = new Duplex({
  readableHighWaterMark:1024, writableHighWaterMark:1024,
  read(){
    const n = Math.min(wire.length-offset,offset<170 ? 3 : 4501);
    if (n) { const bytes = wire.subarray(offset,offset+n); offset += n; this.push(bytes) }
  },
  write(data,enc,cb){output.push(Buffer.from(data));setImmediate(cb)}
});
subscribe('http.server.response.finish',({server:s,socket:peer})=>{
  assert.equal(peer,socket);
  assert.equal(s,server);
  events.push('diagnostic');
});
const server = http.createServer((req,res)=>{
  assert.equal(req.headers['x-id'],'a, b');
  assert.deepEqual(req.headersDistinct['x-id'],['a','b']);
  assert.equal(req.complete,false);
  assert.equal(req.url,'/echo');
  const input = [];
  res.once('finish',()=>events.push('finish'));
  setImmediate(()=>{
    assert(offset<wire.length);
    req.on('data',chunk=>{input.push(chunk);req.pause();setImmediate(()=>req.resume())});
    req.on('end',()=>{
      assert(req.complete);
      assert.deepEqual(req.trailers,{'x-final':'ok'});
      assert.deepEqual(Buffer.concat(input),body);
      res.end(body,()=>events.push('end'));
    });
  });
});
socket.on('finish',()=>{
  const result = Buffer.concat(output);
  assert.equal(result.toString('latin1',0,25),'HTTP/1.1 100 Continue\r\n\r\n');
  assert.deepEqual(result.subarray(result.length-body.length),body);
  assert.deepEqual(events,['end','diagnostic','finish']);
  clearTimeout(guard);
  console.log('ok');
  socket.destroy();
});
assert(server.emit('connection',socket));"#,
        "ok\n",
    );
}

#[test]
fn duplex_delivers_the_original_error_to_response_callbacks() {
    check_http_client(
        "duplex_delivers_the_original_error_to_response_callbacks.cjs",
        r#"const {Duplex} = require('node:stream'), http = require('node:http');
const assert = require('node:assert/strict');
let closed = 0, callbacks = 0;
for (const immediate of [false,true]) {
  const err = new Error('write failed');
  const socket = new Duplex({read(){}, write(chunk,enc,cb){cb(err)}});
  const server = http.createServer((req,res)=>{
    res.on('finish',()=>assert.fail('failure emitted finish'));
    res.on('close',()=>{assert.equal(res.writableFinished,false);closed++});
    const end = e=>{assert.equal(e,err);assert.equal(res.writableFinished,false);callbacks++};
    if (immediate) res.end('hello',end);
    else {
      res.setHeader('Content-Length',5);
      res.write('hello',e=>{assert.equal(e,err);callbacks++});
      setImmediate(()=>res.end(end));
    }
  });
  server.emit('connection',socket);
  socket.push('GET / HTTP/1.1\r\nHost: test\r\n\r\n');
}
process.on('exit',()=>{assert.equal(closed,2);assert.equal(callbacks,3);console.log('ok')});"#,
        "ok\n",
    );
}

#[test]
fn duplex_handles_incomplete_uploads_and_releases_upgrades() {
    check_http_client(
        "duplex_handles_incomplete_uploads_and_releases_upgrades.cjs",
        r#"const {Duplex} = require('node:stream'), http = require('node:http');
const assert = require('node:assert/strict');
const events = [];
function feed(input,eof=false) {
  const socket = new Duplex({read(){},write(chunk,enc,done){done()}});
  const server = http.createServer((req,res)=>{
    assert.equal(req.url,'/short');
    req.once('aborted',()=>events.push('aborted'));
    req.on('error',()=>{});
    req.resume();
    res.once('close',()=>events.push('closed'));
  });
  server.on('clientError',(err,s)=>{assert.equal(s,socket);events.push(err.code);s.destroy()});
  for (const event of ['upgrade','connect']) server.on(event,(req,s,head)=>{
    assert.equal(s,socket);
    assert.equal(req.socket,s);
    events.push(event+' '+req.url+' '+head.toString());
    s.destroy();
  });
  server.emit('connection',socket);
  socket.push(input);
  if (eof) socket.push(null);
}
feed('POST /short HTTP/1.1\r\nHost: test\r\nContent-Length: 15\r\n\r\nhi',true);
feed('WRONG / HTTP/1.1\r\nHost: test\r\n\r\n');
feed('GET /chat HTTP/1.1\r\nConnection: Upgrade\r\nUpgrade: chat\r\nHost: test\r\n\r\nHello');
feed('CONNECT test:443 HTTP/1.1\r\nHost: test:443\r\n\r\nabc');
process.on('exit',()=>{
  assert.deepEqual(events.sort(),['HPE_INVALID_EOF_STATE','HPE_INVALID_METHOD','aborted','closed',
    'connect test:443 abc','upgrade /chat Hello']);
  console.log('ok');
});"#,
        "ok\n",
    );
}

// @ref LLP 0019.003#5-http-server — responses created by a framework use an assigned stream.
#[test]
fn http_response_supports_legacy_construction_and_assigned_writable() {
    check_http_client(
        "assigned.cjs",
        r#"const http = require('node:http'), {Writable} = require('node:stream');
const {inherits} = require('node:util');
function Response(req) { http.ServerResponse.call(this, req); }
inherits(Response, http.ServerResponse);
for (const method of ['GET', 'HEAD']) {
  const chunks = [];
  const sink = new Writable({ write(data, enc, done) { chunks.push(data); done(); } });
  const res = new Response({method, httpVersionMajor:1, httpVersionMinor:1});
  res.assignSocket(sink);
  res.setHeader('content-length', 3);
  res.end('abc', () => {
    const text = Buffer.concat(chunks).toString().split('\r\n\r\n');
    console.log(method, res instanceof http.OutgoingMessage, res._hasBody,
      res.statusCode, res.headersSent, text[1].length);
    res.detachSocket(sink);
  });
}"#,
        "GET true true 200 true 3\nHEAD true false 200 true 0\n",
    );
}

#[test]
fn informational_headers_can_unlock_the_upload() {
    check_http_client(
        "interim_upload.cjs",
        r#"const assert = require('node:assert/strict');
const http = require('node:http');
const guard = setTimeout(() => { throw Error('waiting for HTTP peer'); }, 5000);
let callbacks = 0, checks = 0;
const server = http.createServer((req,res) => {
  assert.equal(req.url, '/page');
  assert.throws(() => res.writeInformation(101), {code:'ERR_HTTP_INVALID_STATUS_CODE'});
  assert.throws(() => res.writeEarlyHints({link:'bad'}), {code:'ERR_INVALID_ARG_VALUE'});
  assert.throws(() => res.writeEarlyHints({link:'</x>',X:'a\r\nb'}), {code:'ERR_INVALID_CHAR'});
  res.writeEarlyHints({link:[]}, () => assert.fail());
  const hints = {link:['</a.css>; rel=preload; as=style','</b.js>; rel=preload; as=script'], 'X-Id':'one'};
  res.writeEarlyHints(hints, () => callbacks++);
  hints.link.length = 0;
  assert.equal(res.headersSent,false);
  req.on('data', data => {
    assert.equal(data.toString(),'ready');
    res.writeProcessing(() => callbacks++);
    res.writeInformation(110, ['X-Stage','render'], () => callbacks++);
    res.setHeader('X-Id','two');
    res.end('body');
    assert.throws(() => res.writeInformation(103), {code:'ERR_HTTP_HEADERS_SENT'});
  });
});
server.on('checkContinue', (req,res) => {
  checks++;
  res.writeContinue();
  req.resume();
  req.on('end', () => res.end('accepted'));
});
server.listen(0,'127.0.0.1',async () => {
  const opts = {host:'127.0.0.1',port:server.address().port,method:'POST'};
  function exchange(path, headers) {
    return new Promise((resolve, reject) => {
      const seen = [];
      const req = http.request({...opts,path,headers}, res => {
        let text = '';
        res.on('data', buf => text += buf);
        res.on('end', () => resolve([seen,res.statusCode,res.headers['x-id'],text]));
      });
      req.on('error', reject);
      req.on('information', msg => {
        seen.push(msg.statusCode);
        if (msg.statusCode === 103) {
          assert.equal(msg.headers['x-id'],'one');
          assert.equal(msg.headers.link,'</a.css>; rel=preload; as=style, </b.js>; rel=preload; as=script');
          req.end('ready');
        }
        if (msg.statusCode === 110) assert.equal(msg.headers['x-stage'],'render');
      });
      req.on('continue', () => req.end('upload'));
      if (path === '/page') req.flushHeaders();
      else if (path === '/reject') req.end();
    });
  }
  assert.deepEqual(await exchange('/page',{'Content-Length':5}), [[103,102,110],200,'two','body']);
  assert.equal(callbacks,3);
  assert.deepEqual(await exchange('/wait',{'Expect':'100-continue','Content-Length':6}), [[100],200,undefined,'accepted']);
  assert.equal(checks,1);
  const opts417 = {'Expect':'no','Content-Length':0};
  assert.deepEqual(await exchange('/reject',opts417), [[],417,undefined,'']);
  server.once('checkExpectation',(req,res) => res.end('special'));
  assert.deepEqual(await exchange('/reject',opts417), [[],200,undefined,'special']);
  server.close(() => {clearTimeout(guard);console.log('ok');});
});"#,
        "ok\n",
    );
}

#[test]
fn hints_follow_the_previous_pipelined_body() {
    check_http_client(
        "pipelined_hints.cjs",
        r#"const assert = require('node:assert/strict');
const http = require('node:http'), net = require('node:net');
const guard = setTimeout(() => { throw Error('waiting for pipelined requests'); }, 5000);
let first;
const server = http.createServer((req,res) => {
  res.sendDate = false;
  if (req.url === '/first') {
    first = res;
    res.write('HTTP/1.1 100 Continue\r\n\r\n');
    return;
  }
  res.cork();
  res.writeEarlyHints({link:'</two>; rel=preload'});
  res.writeProcessing();
  res.end('second');
  setImmediate(() => first.end('first'));
});
server.listen(0,'127.0.0.1',() => {
  const socket = net.connect(server.address().port,'127.0.0.1',() => {
    socket.write('GET /first HTTP/1.1\r\nHost: localhost\r\n\r\n' +
      'GET /second HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n');
  });
  let text = '';
  socket.on('data', buf => text += buf);
  socket.on('end', () => {
    assert.ok(text.includes('HTTP/1.1 100 Continue\r\n\r\n'));
    assert.ok(text.includes('first\r\n0\r\n\r\nHTTP/1.1 103 Early Hints\r\nLink: </two>; rel=preload\r\n\r\nHTTP/1.1 102 Processing\r\n\r\nHTTP/1.1 200 OK\r\n'),text);
    assert.ok(text.endsWith('\r\n\r\nsecond'));
    server.close(() => {clearTimeout(guard);console.log('ok');});
  });
});"#,
        "ok\n",
    );
}

#[test]
fn declining_continue_finishes_without_the_upload() {
    check_http_client(
        "declining_continue_finishes_without_the_upload.cjs",
        r#"const http = require('node:http'), net = require('node:net');
const assert = require('node:assert/strict');
const guard = setTimeout(() => process.exit(2),5000);
const server = http.createServer(() => assert.fail());
server.on('checkContinue', (req,res) => {
  res.writeHead(401);
  res.end('denied');
});
server.listen(0,'127.0.0.1', () => {
  const socket = net.connect(server.address().port,'127.0.0.1', () => {
    socket.write('POST / HTTP/1.1\r\nHost: localhost\r\nExpect: 100-continue\r\nContent-Length: 10\r\n\r\n');
  });
  let wire = '';
  socket.on('data',bytes => wire += bytes);
  socket.on('end',() => {
    assert.ok(wire.startsWith('HTTP/1.1 401 Unauthorized\r\n'));
    assert.match(wire,/\r\nConnection: close\r\n/i);
    assert.ok(wire.includes('denied'));
    server.close(()=>{clearTimeout(guard);console.log('ok');});
  });
});"#,
        "ok\n",
    );
}

#[test]
fn continue_on_a_custom_duplex_preserves_explicit_writes() {
    check_http_client(
        "continue_on_a_custom_duplex_preserves_explicit_writes.cjs",
        r#"const {request} = require('node:http');
const {Duplex} = require('node:stream');
const assert = require('node:assert/strict');
let done = 0;
for (const method of ['GET','POST']) {
  const sent = [];
  const socket = new Duplex({
    read() {},
    write(data, enc, cb) {
      sent.push(data);
      cb();
      if (sent.length === 1) setImmediate(() => socket.push('HTTP/1.1 100 Continue\r\n\r\n'));
    }
  });
  const req = request({method, createConnection:()=>socket, headers:{Expect:'100-continue'}});
  assert.equal(req.getHeader('host'),'localhost:80');
  req.on('error',assert.fail);
  req.on('continue',() => req.end('data',() => {
    const wire = Buffer.concat(sent).toString('latin1');
    const boundary = wire.indexOf('\r\n\r\n');
    assert.ok(boundary > 0);
    assert.equal(wire.slice(boundary+4),method === 'POST' ? '4\r\ndata\r\n0\r\n\r\n' : 'data');
    assert.ok(wire.includes('Connection: '+(method === 'POST' ? 'keep-alive' : 'close')+'\r\n'));
    socket.push('HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n');
    socket.push(null);
  }));
  req.on('response',res=>{
    res.on('end',()=>{if (++done === 2) console.log('ok');});
    res.resume();
  });
}"#,
        "ok\n",
    );
}

// @ref LLP 0019.003#52-http-client — exercise real connection pooling in both hosts.
#[test]
fn agents_and_optimized_empty_requests_reuse_a_socket() {
    check_http_client(
        "agents_and_optimized_empty_requests_reuse_a_socket.cjs",
        r#"const http = require('node:http'), https = require('node:https'), {inherits} = require('node:util');
const assert = require('node:assert/strict');
const {EventEmitter} = require('node:events');
assert.equal(Object.getPrototypeOf(https.Agent),http.Agent);
assert.equal(Object.getPrototypeOf(http.Agent),EventEmitter);
for (const mod of [http, https]) {
  const {Agent} = mod;
  function Pool(opts) {
    this.stamp = 42;
    assert.equal(Agent.call(this,opts),undefined);
    assert.equal(this.stamp,42);
  }
  inherits(Pool,Agent);
  class Sub extends Agent {}
  const opts = {keepAlive:true,maxSockets:1};
  for (const a of [Agent(opts), new Agent(opts),new Pool(opts),new Sub(opts)]) {
    assert.ok(a instanceof EventEmitter && a instanceof Agent && a instanceof http.Agent);
    assert.equal(a.keepAlive,true);
    assert.equal(a.maxSockets,1);
    assert.equal(a.defaultPort,mod === http ? 80 : 443);
    assert.equal(a.protocol,mod === http ? 'http:' : 'https:');
    assert.equal(a.getName({host:'example.org',port:81}),mod.globalAgent.getName({host:'example.org',port:81}));
    a.destroy();
  }
}
const timer = setTimeout(() => process.exit(2),5000);
const agent = http.Agent({keepAlive:true,maxSockets:1});
assert.throws(()=>http.createServer({optimizeEmptyRequests:0}),{code:'ERR_INVALID_ARG_TYPE'});
let socket, late = 0;
const server = http.createServer({optimizeEmptyRequests:true},(req,res)=>{
  if (socket) assert.equal(socket,req.socket);
  socket = req.socket;
  const empty = req.url === '/empty';
  assert.equal(req._dumped,empty);
  assert.equal(req.readableEnded,empty);
  assert.equal(req.destroyed,empty);
  assert.equal(req.closed,empty);
  if (empty) {
    assert.equal(req.aborted,false);
    assert.equal(req.signal.aborted,true);
    req.on('end',assert.fail);
    req.on('close',assert.fail);
  }
  res.on('error',assert.fail);
  res.on('close',()=>{
    assert.equal(res.write('extra',err=>{
      assert.equal(err.code,'ERR_STREAM_WRITE_AFTER_END');
      late++;
    }),false);
  });
  res.end(req.url);
});
server.listen(0,'127.0.0.1',async()=>{
  for (const path of ['/empty','/zero','/empty']) {
    const headers = path === '/zero' ? {'Content-Length':'0'} : {};
    await new Promise((resolve,reject)=>{
      http.get({host:'127.0.0.1',port:server.address().port,path,agent,headers},res=>{
        let body = '';
        res.on('data',d=>body+=d);
        res.on('end',()=>{assert.equal(body,path);resolve();});
      }).on('error',reject);
    });
  }
  assert.equal(late,3);
  agent.destroy();
  server.close(()=>{clearTimeout(timer);console.log('ok');});
});"#,
        "ok\n",
    );
}

// @ref LLP 0019.003#52-http-client — exercise real connection pooling in both hosts.
#[test]
fn socket_listeners_observe_both_sides_of_an_agent_handoff() {
    check_http_client(
        "socket_listeners_observe_both_sides_of_an_agent_handoff.cjs",
        r#"const assert = require('node:assert/strict'), http = require('node:http');
const guard = setTimeout(()=>process.exit(2),5000);
const log = [];
class Pool extends http.Agent {
  createConnection(opts,callback) {
    const socket = super.createConnection(opts,callback);
    socket.on('free',()=>observe('connector',socket));
    return socket;
  }
}
const agent = new Pool({keepAlive:true,maxSockets:1});
function observe(type,socket) {
  log.push([type,socket._httpMessage?.path,Object.values(agent.requests).flat().length,
    Object.values(agent.freeSockets).flat().length]);
}
agent.on('free',socket=>observe('agent',socket));
const server = http.createServer((req,res)=>res.end(req.url));
server.listen(0,'127.0.0.1',()=>{
  let ended = 0;
  for(let n=0;n<3;n++) {
    const req = http.get({host:'127.0.0.1',port:server.address().port,path:'/'+n,agent},res=>{
      res.resume();
      res.on('end',()=>{
        if (++ended === 3) setImmediate(()=>{
          assert.deepEqual(log,[
            ['connector','/0',2,0],['agent','/1',1,0],['request','/1',1,0],
            ['connector','/1',1,0],['agent','/2',0,0],['request','/2',0,0],
            ['connector','/2',0,0],['agent',undefined,0,1],['request',undefined,0,1],
          ]);
          agent.destroy();
          server.close(()=>{clearTimeout(guard);console.log('ok');});
        });
      });
    });
    if (!n) req.once('socket',s=>s.on('free',()=>observe('request',s)));
  }
});"#,
        "ok\n",
    );
}

// @ref LLP 0019.003#5-http-server — a short POST and the peer's write
// shutdown can both be waiting before the first request is dispatched.
#[test]
fn complete_post_before_dispatch_can_reply_after_reading() {
    check_http_client(
        "one-read.cjs",
        r#"const assert = require("node:assert/strict");
const http = require("node:http"), net = require("node:net");
const guard = setTimeout(() => { throw Error("missing reply"); },8000);
const server = http.createServer((req,res) => {
  let body = "";
  req.setEncoding("utf8");
  req.on("data",piece => body += piece);
  req.on("end",() => {
    assert.equal(body,"all at once");
    assert.equal(req.complete,true);
    assert.equal(req.aborted,false);
    process.nextTick(() => res.end("received"));
  });
});
server.listen(0,"127.0.0.1",() => {
  const peer = net.connect(server.address().port,"127.0.0.1");
  let reply = "";
  peer.setEncoding("latin1");
  peer.on("data",data => reply += data);
  peer.on("end",() => {
    assert(reply.endsWith("\r\n\r\nreceived"));
    server.close(() => { clearTimeout(guard); console.log("ok"); });
  });
  peer.end("POST / HTTP/1.1\r\nHost: localhost\r\nContent-Length: 11\r\n\r\nall at once");
});
"#,
        "ok\n",
    );
}

// @ref LLP 0019.003#5-http-server — compare middleware bytes with the TCP peer.
#[test]
fn corked_response_socket_writes() {
    check_http_client("writes.cjs", include_str!("../fixtures/http-cork.cjs"), "ok\n");
    check_http_client("failed.cjs", include_str!("../fixtures/http-cork-failure.cjs"), "ok\n");
}
