// @ref LLP 0019.003#51-duplex-tcp — datagrams share DNS and the network
// host with TCP, but one send is always one message, including empty input.
export function init(host, handle) {
  const {modules, proc, Buffer, EventEmitter, bindContext} = handle._ctx;
  const type = (...args) => handle._ctx.argumentTypeError(...args);
  const net = modules["node:net"];
  const sockets = new Map();
  const error = (code, message, Type = Error) => Object.assign(new Type(message), {code});
  const alreadyBound = () => error("ERR_SOCKET_ALREADY_BOUND", "Socket is already bound");
  const connected = () => error("ERR_SOCKET_DGRAM_IS_CONNECTED", "Already connected");
  const disconnected = () => error("ERR_SOCKET_DGRAM_NOT_CONNECTED", "Not connected");
  function portOf(value, zero) {
    if ((typeof value !== "number" && typeof value !== "string") ||
        String(value).trim() === "" || !Number.isInteger(+value) || +value < (zero ? 0 : 1) || +value > 65535)
      throw error("ERR_SOCKET_BAD_PORT", "Port should be " + (zero ? ">= " : "> ") +
        "0 and < 65536. Received " + String(value) + ".", RangeError);
    return +value;
  }
  function endpoint(info) {
    return {address:info.address, family:net.isIPv6(info.address) ? "IPv6" : "IPv4", port:info.port};
  }
  function annotate(err, address, port) {
    if (!address || !err.syscall || err.syscall === "getaddrinfo") return err;
    err.address = address;
    if (port) err.port = port;
    err.message = err.syscall + " " + err.code + " " + address + (port ? ":" + port : "");
    return err;
  }
  function packet(msg, slice, offset, length) {
    function bytes(part) {
      if (typeof part === "string") return Buffer.from(part);
      if (ArrayBuffer.isView(part)) return Buffer.from(part.buffer,part.byteOffset,part.byteLength);
      throw type(Array.isArray(msg) ? "buffer list arguments" : "buffer",
        "string or an instance of Buffer, TypedArray, or DataView", msg);
    }
    if (!slice) return Array.isArray(msg) ? Buffer.concat(msg.map(bytes)) : bytes(msg);
    const buf = bytes(msg);
    offset >>>= 0;
    length >>>= 0;
    if (offset > buf.length || offset + length > buf.length) {
      const field = offset > buf.length ? "offset" : "length";
      throw error("ERR_BUFFER_OUT_OF_BOUNDS", '"' + field + '" is outside of buffer bounds',RangeError);
    }
    return buf.subarray(offset,offset+length);
  }

  class Socket extends EventEmitter {
    constructor(options, listener) {
      super();
      const opts = typeof options === "string" ? {type:options} : options ?? {};
      if (opts.type !== "udp4" && opts.type !== "udp6")
        throw error("ERR_SOCKET_BAD_TYPE","Bad socket type specified. Valid types are: udp4, udp6", TypeError);
      if (opts.lookup !== undefined && typeof opts.lookup !== "function")
        throw type("lookup","function",opts.lookup);
      for (const name of ["sendBufferSize","recvBufferSize"]) {
        if (opts[name] !== undefined && typeof opts[name] !== "number") throw type(name,"number",opts[name]);
      }
      for (const name of ["sendBlockList","receiveBlockList"]) {
        if (opts[name] != null && !net.BlockList.isBlockList(opts[name])) throw type(name,"BlockList",opts[name]);
      }
      this.type = opts.type;
      this._family = opts.type === "udp4" ? 4 : 6;
      this._opts = {...opts};
      this._refed = true;
      this._id = this._queuedBytes = 0;
      this._closed = this._binding = this._connected = this._connecting = false;
      this._afterBind = [];
      this._writes = [];
      this._deliver = bindContext((kind,value,info)=>this._event(kind,value,info));
      if (listener) this.on("message",listener);
      if (opts.signal !== undefined) {
        if (typeof opts.signal?.aborted !== "boolean" || typeof opts.signal.addEventListener !== "function")
          throw type("options.signal","AbortSignal",opts.signal);
        const sub = EventEmitter.addAbortListener(opts.signal,()=>{ if (!this._closed) this.close(); });
        this.once("close",()=>sub[Symbol.dispose]());
      }
    }
    _check() {
      if (this._closed) throw error("ERR_SOCKET_DGRAM_NOT_RUNNING","Not running");
    }
    _checkFamily(ip,syscall) {
      if (net.isIP(ip) !== this._family)
        throw Object.assign(error("EINVAL","Invalid address family"),{syscall,errno:-22});
    }
    _resolve(address, sync, cb) {
      if (typeof address !== "string") throw type("address","string",address);
      if (sync) {
        if (!net.isIP(address)) throw error("ERR_INVALID_ARG_VALUE","Expected an IP address",TypeError);
        return cb(null,address);
      }
      const lookup = this._opts.lookup;
      if (!lookup && net.isIP(address) === this._family) return proc.nextTick(cb,null,address);
      const resolve = lookup ?? modules["node:dns"]?.lookup;
      if (!resolve) return proc.nextTick(cb,error("ENOTFOUND","Cannot resolve " + address));
      resolve(address,this._family,cb);
    }
    _address(name) {
      this._check();
      if (!this._id) throw Object.assign(error("EBADF","getsockname EBADF"),{syscall:"getsockname",errno:-9});
      return endpoint(host.dgram(name,this._id));
    }
    address() { return this._address("address"); }
    remoteAddress() {
      this._check();
      if (!this._connected) throw disconnected();
      return this._address("remoteAddress");
    }
    bind(port, address, cb) {
      if (typeof port === "function") { cb = port; port = 0; }
      if (typeof address === "function") { cb = address; address = undefined; }
      const opt = port && typeof port === "object" ? port : {port,address};
      this._bind(opt,false,cb);
      return this;
    }
    bindSync(options = {}) {
      if (!options || typeof options !== "object") throw type("options","object",options);
      this._bind(options,true);
      return this.address();
    }
    _bind(options, sync, cb) {
      this._check();
      if (this._id || this._binding) throw alreadyBound();
      if (options.fd !== undefined) throw error("ERR_NOT_IMPLEMENTED","UDP descriptor adoption is unavailable");
      const port = portOf(options.port ?? 0,true);
      const address = options.address || (this._family === 4 ? "0.0.0.0" : "::");
      this._binding = true;
      const ready = () => {
        if (this._closed) return;
        if (cb) this.once("listening",cb);
        this.emit("listening");
        for (const fn of this._afterBind.splice(0)) fn();
      };
      const o = this._opts;
      const complete = (err,incoming) => {
        if (this._closed) return incoming?.close();
        this._binding = false;
        if (err) {
          this._connecting = false;
          this._afterBind.length = 0;
          if (sync) throw err;
          return this.emit("error",err);
        }
        if (incoming) {
          // @ref LLP 0019.003#44-child-processes — the caller's socket
          // takes over the received descriptor before the first packet.
          this._id = incoming._id;
          incoming._id = 0;
          incoming._closed = true;
          if (!this._refed) host.dgram("ref",this._id,false);
        }
        sockets.set(this._id,this);
        if (o.recvBufferSize) this.setRecvBufferSize(o.recvBufferSize);
        if (o.sendBufferSize) this.setSendBufferSize(o.sendBufferSize);
        if (sync) proc.nextTick(ready);
        else ready();
      };
      try {
        this._resolve(address,sync,(err,ip)=>{
          if (this._closed) return;
          if (err) return complete(err);
          try { this._checkFamily(ip,"bind"); }
          catch (failure) { return complete(annotate(failure,ip,port)); }
          if (!sync && !options.exclusive && !o.reusePort && handle._ctx.clusterListen) {
            return modules["node:cluster"]._getServer(this,{
              udp:this.type,host:ip,port,reuseAddr:!!o.reuseAddr,ipv6Only:!!o.ipv6Only,
            },complete);
          }
          try {
            this._id = host.dgram("bind",0,ip,port,!!o.reuseAddr,!!o.reusePort,!!o.ipv6Only,
              this._refed,handle._ctx.sharedListeners?.has(this));
          } catch (failure) { return complete(annotate(failure,ip,port)); }
          complete();
        });
      } catch (err) { this._binding = false; throw err; }
    }
    _bound(fn) {
      if (this._id) return fn();
      this._afterBind.push(bindContext(fn));
      if (!this._binding) this.bind({exclusive:true});
    }
    _checkPeer(ip,syscall) {
      this._checkFamily(ip,syscall);
      if (this._opts.sendBlockList?.check(ip,this._family === 4 ? "ipv4" : "ipv6"))
        throw error("ERR_IP_BLOCKED","IP address is blocked: " + ip);
    }
    connect(port, address, cb) {
      if (typeof address === "function") { cb = address; address = undefined; }
      this._connect(port,address,false,cb);
    }
    connectSync(port, address) { this._connect(port,address,true); }
    _connect(port, address, sync, cb) {
      port = portOf(port,false);
      this._check();
      if (this._connecting || this._connected) throw connected();
      address ||= this._family === 4 ? "127.0.0.1" : "::1";
      if (typeof address !== "string") throw type("address","string",address);
      if (sync && !this._id) this.bindSync();
      this._connecting = true;
      const done = (err,ip) => {
        if (this._closed) return;
        this._connecting = false;
        if (!err) {
          try {
            this._checkPeer(ip,"connect");
            host.dgram("connect",this._id,ip,port);
          } catch (failure) { err = annotate(failure,ip,port); }
        }
        if (err) {
          if (sync) throw err;
          if (cb) cb(err);
          else this.emit("error",err);
          return;
        }
        this._connected = true;
        if (cb) this.once("connect",cb);
        proc.nextTick(()=>{ if (!this._closed && this._connected) this.emit("connect"); });
      };
      this._bound(()=>{
        try { this._resolve(address,sync,done); }
        catch (err) { this._connecting = false; throw err; }
      });
    }
    disconnect() {
      this._check();
      if (!this._connected) throw disconnected();
      host.dgram("disconnect",this._id);
      this._connected = false;
    }
    sendto(msg,offset,length,port,address,cb) {
      if (typeof offset !== "number") throw type("offset","number",offset);
      if (typeof length !== "number") throw type("length","number",length);
      if (typeof port !== "number") throw type("port","number",port);
      if (typeof address !== "string") throw type("address","string",address);
      return this.send(msg,offset,length,port,address,cb);
    }
    send(msg,...args) {
      const cb = typeof args[args.length-1] === "function" ? bindContext(args.pop()) : undefined;
      const peer = this._connected;
      const slice = peer ? args.length === 2 && typeof args[1] === "number" : args.length >= 3;
      const data = packet(msg,slice,args[0],args[1]);
      let port, address;
      if (peer) {
        if (args.length && !slice) throw connected();
      } else {
        port = portOf(args[slice ? 2 : 0],false);
        address = args[slice ? 3 : 1];
        if (address != null && typeof address !== "string") throw type("address","string",address);
        address ||= this._family === 4 ? "127.0.0.1" : "::1";
      }
      this._check();
      const submit = (err,ip) => {
        if (this._closed) return;
        if (!err) {
          try {
            if (!peer) this._checkPeer(ip,"send");
            // Zero means queued. The extra one distinguishes an
            // immediate empty datagram from a pending write.
            const sent = host.dgram("send",this._id,ip,port,data);
            if (sent) {
              if (cb) proc.nextTick(cb,null,sent-1);
              return;
            }
          } catch (failure) { err = annotate(failure,ip,port); }
        }
        if (err) {
          if (cb) proc.nextTick(cb,err);
          else proc.nextTick(()=>this.emit("error",err));
          return;
        }
        this._writes.push({cb,ip,port,size:data.length});
        this._queuedBytes += data.length;
      };
      this._bound(()=>peer ? submit() : this._resolve(address,false,submit));
    }
    getSendQueueCount() { return this._writes.length; }
    getSendQueueSize() { return this._queuedBytes; }
    _event(kind,value,info) {
      if (kind === 0) {
        if (this._closed) return;
        const peer = endpoint(info);
        if (this._opts.receiveBlockList?.check(peer.address,peer.family)) return;
        const data = Buffer.from(value.buffer,value.byteOffset,value.byteLength);
        peer.size = data.length;
        this.emit("message",data,peer);
      } else if (kind === 1) {
        const item = this._writes.shift();
        this._queuedBytes -= item.size;
        const err = value ? annotate(value,item.ip,item.port) : null;
        if (item.cb) item.cb(err,info);
        else if (err) this.emit("error",err);
      } else if (kind === 2) this.emit("error",value);
      else {
        sockets.delete(this._id);
        this._id = 0;
        this._closed = true;
        this.emit("close");
      }
    }
    _ref(refed) {
      this._refed = refed;
      if (this._id && !this._closed) host.dgram("ref",this._id,refed);
      return this;
    }
    ref() { return this._ref(true); }
    unref() { return this._ref(false); }
    close(cb) {
      this._check();
      if (typeof cb === "function") this.once("close",cb);
      if (this._binding && this._afterBind.length) {
        this._afterBind.push(()=>this.close());
        return this;
      }
      this._closed = true;
      if (this._id) host.dgram("close",this._id);
      // The coordinator still owns the shared port. Once writes are
      // done, detach this worker before its next interval callback.
      if (this._id && handle._ctx.clusterServers?.has(this) && !this._writes.length) {
        sockets.delete(this._id);
        this._id = 0;
      }
      if (!this._id) proc.nextTick(()=>this.emit("close"));
      return this;
    }
    async [Symbol.asyncDispose]() {
      if (!this._closed) await new Promise(resolve=>this.close(resolve));
    }
    _option(name,n,group,iface,source) {
      this._check();
      if (!this._id) {
        if (name.endsWith("BufferSize")) {
          const syscall = name.includes("Send") ? "uv_send_buffer_size" : "uv_recv_buffer_size";
          const info = {syscall,code:"EBADF",errno:-9,message:"bad file descriptor"};
          throw Object.assign(error("ERR_SOCKET_BUFFER_SIZE","Could not get or set buffer size: " +
            syscall + " returned EBADF (bad file descriptor)"),{name:"SystemError",info});
        }
        throw Object.assign(error("EBADF",name+" EBADF"),{syscall:name,errno:-9});
      }
      try { return host.dgram(name,this._id,n,group,iface,source); }
      catch (err) { err.message = name+" "+err.code; throw err; }
    }
    getSendBufferSize() { return this._option("getSendBufferSize"); }
    getRecvBufferSize() { return this._option("getRecvBufferSize"); }
    _size(name,n) {
      if (!Number.isInteger(n) || n < 0 || n > 0x7fffffff)
        throw error("ERR_SOCKET_BAD_BUFFER_SIZE","Buffer size must be a positive integer",RangeError);
      this._option(name,n);
    }
    setSendBufferSize(n) { this._size("setSendBufferSize",n); }
    setRecvBufferSize(n) { this._size("setRecvBufferSize",n); }
    setBroadcast(value) { this._option("setBroadcast",+!!value); }
    _ttl(name,ttl) {
      if (typeof ttl !== "number") throw type("ttl","number",ttl);
      this._option(name,ttl);
      return ttl;
    }
    setTTL(ttl) { return this._ttl("setTTL",ttl); }
    setMulticastTTL(ttl) { return this._ttl("setMulticastTTL",ttl); }
    setMulticastLoopback(value) {
      this._option("setMulticastLoopback",+!!value);
      return value;
    }
    setMulticastInterface(iface) {
      if (typeof iface !== "string") throw type("multicastInterface","string",iface);
      this._option("setMulticastInterface",0,undefined,iface);
    }
    _membership(name,group,iface) {
      this._check();
      if (!group) throw error("ERR_MISSING_ARGS",'The "multicastAddress" argument must be specified',TypeError);
      if (!this._id) this.bindSync();
      this._option(name,0,group,iface);
    }
    addMembership(group,iface) { this._membership("addMembership",group,iface); }
    dropMembership(group,iface) { this._membership("dropMembership",group,iface); }
    _sourceMembership(name,source,group,iface) {
      this._check();
      if (typeof source !== "string") throw type("sourceAddress","string",source);
      if (typeof group !== "string") throw type("groupAddress","string",group);
      if (!this._id) this.bindSync();
      this._option(name,0,group,iface,source);
    }
    addSourceSpecificMembership(source,group,iface) {
      this._sourceMembership("addSourceSpecificMembership",source,group,iface);
    }
    dropSourceSpecificMembership(source,group,iface) {
      this._sourceMembership("dropSourceSpecificMembership",source,group,iface);
    }
  }
  handle._ctx.isDatagram = socket => socket instanceof Socket;
  handle._ctx.receiveDatagram = (type,id) => {
    const socket = new Socket(type);
    socket._id = id;
    sockets.set(id,socket);
    return socket;
  };
  handle._ctx.udpResources = active => {
    for (const socket of sockets.values())
      if (socket._refed && !socket._closed) active.push("UDPWrap");
  };
  handle.onDatagram = handle._ctx.turn((id,kind,value,info)=>sockets.get(id)?._deliver(kind,value,info));
  modules["node:dgram"] = {Socket,createSocket(options,listener) { return new Socket(options,listener); }};
}
