const http = require('node:http');
const net = require('node:net');
const assert = require('node:assert/strict');
const {once} = require('node:events');
const guard = setTimeout(()=>{throw Error('response stalled')},10000);
const observed = [], order = [], writes = [], callbacks = [];
let previous;
const server = http.createServer((req,res)=>{
  res.sendDate = false;
  if (req.url==='/one') {
    previous = res;
    return;
  }
  if (req.url==='/two') {
    res.end(Buffer.from('second'));
    setImmediate(()=>previous.end('first'));
    return;
  }
  res.cork();
  res.cork();
  res.writeHead(200,{'X-Id':'response'});
  res.write('abc',()=>callbacks.push('abc'));
  const first = req.socket.bytesWritten;
  res.write('é',()=>callbacks.push('utf8'));
  res.uncork();
  res.write(Buffer.from('def'),()=>callbacks.push('buffer'));
  assert.equal(first,req.socket.bytesWritten);
  res.uncork();
  res.addTrailers({'X-Memo':'ok'});
  res.end('123',()=>callbacks.push('end'));
});
server.on('connection',socket=>{
  const write = socket.write;
  const parts = [];
  observed.push(parts);
  socket.write = function(data,encoding,done) {
    assert.equal(this,socket);
    const path = this._httpMessage.req.url;
    if (path!==order.at(-1)) order.push(path);
    if (data==='abc') data='ABC';
    if (Buffer.isBuffer(data) && data.toString()==='def') data=Buffer.from('DEF');
    parts.push(typeof data==='string'?Buffer.from(data,encoding||'utf8'):Buffer.from(data));
    const cb = typeof done==='function' ? err=>{writes.push(path);done(err)} : done;
    return write.call(this,data,encoding,cb);
  };
});
server.listen(0,'127.0.0.1',async()=>{
  async function request(paths){
    const socket=net.connect(server.address().port,'127.0.0.1');
    const chunks=[];
    socket.on('data',c=>chunks.push(c));
    socket.write(paths.map((path,i)=>'GET '+path+' HTTP/1.1\r\nHost: localhost\r\n'+
      (i===paths.length-1?'Connection: close\r\n':'')+'\r\n').join(''));
    await once(socket,'end');
    const bytes=Buffer.concat(chunks);
    assert.ok(Buffer.concat(observed.at(-1)).equals(bytes));
    return bytes.toString();
  }
  const first=await request(['/chunks']);
  assert.equal(first.split('\r\n\r\n').slice(1).join('\r\n\r\n'),
    '3\r\nABC\r\n5\r\néDEF\r\n3\r\n123\r\n0\r\nX-Memo: ok\r\n\r\n');
  assert.deepEqual(callbacks,['abc','utf8','buffer','end']);
  assert.deepEqual(observed[0].slice(1).map(b=>b.toString()),
    ['\r\n','ABC','\r\n','5','\r\n','é','DEF','\r\n','3','\r\n','123','\r\n','0\r\nX-Memo: ok\r\n\r\n']);
  assert.deepEqual(writes,['/chunks','/chunks','/chunks','/chunks']);
  const pair=await request(['/one','/two']);
  assert.ok(pair.includes('\r\n\r\nfirstHTTP/1.1 200 OK\r\n'));
  assert.ok(pair.endsWith('\r\n\r\nsecond'));
  assert.deepEqual(order,['/chunks','/one','/two']);
  server.close(()=>{clearTimeout(guard);console.log('ok')});
});
