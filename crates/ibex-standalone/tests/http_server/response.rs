//! @ref LLP 0019.003#5-http-server — status lines and headers over HTTP/1.
use super::check_http_client;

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
