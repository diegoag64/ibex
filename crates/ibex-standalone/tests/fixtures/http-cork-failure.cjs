const http = require('node:http');
const net = require('node:net');
const assert = require('node:assert/strict');
const {once} = require('node:events');
const guard = setTimeout(()=>{throw Error('stalled')},10000);
const server=http.createServer((req,res)=>{
  const socket=req.socket;
  res.sendDate=false;
  const write=socket.write;
  socket.write=function(data,enc,cb){
    if(req.url==='/missing')return true;
    if(req.url==='/large')return write.call(this,data+'extra',enc,cb);
    if(req.url==='/framing' && typeof data==='string')return write.call(this,data.replace('HTTP','TEST'),enc,cb);
    if(data==='0\r\n\r\n')throw new Error('terminal');
    return write.call(this,data,enc,cb);
  };
  if(req.url==='/group') {
    res.cork();
    res.write('x');
    res.write('y');
    res.write('z');
    socket.write=write;
    return res.end('!');
  }
  res.writeHead(200);
  assert.throws(()=>res.end('one'),req.url==='/end' ? /terminal/ :
    {code:req.url==='/framing'?'ERR_NOT_IMPLEMENTED':'ERR_HTTP_CONTENT_LENGTH_MISMATCH'});
});
server.listen(0,'127.0.0.1',async()=>{
  for (const path of ['/missing','/large','/framing','/end','/group']) {
    const s=net.connect(server.address().port,'127.0.0.1');
    let text='';
    s.on('data',b=>text+=b);
    s.write('GET '+path+' HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n');
    await once(s,'end');
    if (path==='/group')assert.ok(text.endsWith('\r\n\r\n1\r\nx\r\n3\r\nyz!\r\n0\r\n\r\n'),text);
    else assert.ok(!text.includes('TEST'));
  }
  server.close(()=>{clearTimeout(guard);console.log('ok')});
});
