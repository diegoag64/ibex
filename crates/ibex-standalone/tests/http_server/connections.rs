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
legacy.resume();
legacy.write('GET / HTTP/1.0\r\nHost: localhost\r\n\r\n');
await once(legacy,'close');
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
