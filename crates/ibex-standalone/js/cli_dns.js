// @ref LLP 0019.003#51-duplex-tcp — DNS record queries use the standalone
// UDP and TCP transports. System address lookups stay on getaddrinfo.
export function init(host, handle) {
  const {modules,proc,Buffer,bindContext} = handle._ctx;
  const argumentTypeError = (...args) => handle._ctx.argumentTypeError(...args);
  const dns = modules["node:dns"];
  const net = modules["node:net"];
  const dgram = modules["node:dgram"];
  const kinds = {A:1,NS:2,CNAME:5,SOA:6,PTR:12,MX:15,TXT:16,AAAA:28,SRV:33,NAPTR:35,TLSA:52,ANY:255,CAA:257};
  const byCode = new Map(Object.entries(kinds).map(([name,code])=>[code,name]));
  const order = ["CNAME","A","AAAA","MX","NS","TXT","SRV","PTR","NAPTR","SOA","TLSA","CAA"];
  const invalid = (message,code="ERR_INVALID_ARG_VALUE") => Object.assign(new TypeError(message),{code});
  const ipError = ip => invalid("Invalid IP address: " + ip,"ERR_INVALID_IP_ADDRESS");
  class OptionError extends RangeError {
    toString() { return this.name + " [ERR_OUT_OF_RANGE]: " + this.message; }
  }
  function option(options,key,min,fallback) {
    const value = options?.[key];
    if (value === undefined) return fallback;
    if (typeof value !== "number") throw argumentTypeError("options."+key,"number",value);
    if (!Number.isInteger(value) || value < min || value > 2147483647) {
      const range = Number.isInteger(value) ? ">= "+min+" && <= 2147483647" : "an integer";
      const err = new OptionError('The value of "options.'+key+'" is out of range. It must be '+range+'. Received '+value);
      err.code = "ERR_OUT_OF_RANGE";
      throw err;
    }
    return value;
  }
  function endpoint(value) {
    let ip = value, port = 53;
    if (!net.isIP(ip)) {
      const match = /^\[([^\]]+)\](?::(\d+))?$/.exec(ip) || /^([^:]+):(\d+)$/.exec(ip);
      if (!match) throw ipError(value);
      ip = match[1];
      if (match[2] !== undefined) port = Number(match[2]);
    }
    const family = net.isIP(ip);
    if (!family || !port || port > 65535) throw ipError(value);
    const address = host.ipFamily(ip,true)[0];
    return {address,port,family};
  }
  function defaults() {
    const list = [];
    let config = "";
    try { config = modules["node:fs"].readFileSync("/etc/resolv.conf","utf8"); } catch {}
    for (const line of config.split("\n")) {
      const match = /^\s*nameserver\s+([^\s#;]+)/.exec(line);
      if (match && net.isIP(match[1])) list.push(endpoint(match[1]));
    }
    return list.length ? list : [endpoint("127.0.0.1")];
  }
  class Channel {
    constructor(options) {
      const timeout = option(options,"timeout",-1,-1);
      this.timeout = timeout < 0 ? 1000 : Math.max(1,timeout);
      this.tries = option(options,"tries",1,3);
      this.maxTimeout = option(options,"maxTimeout",0,0) || 2147483647;
      this.pending = new Set();
      this.local = {};
      this.preferred = 0;
    }
    getServers() { return this.servers ??= defaults(); }
  }
  class ResolverBase {
    constructor(options) { this._handle = new Channel(options); }
    getServers() {
      const servers = this._handle.getServers() || [];
      return servers.map(({family,address,port}) => port === 53 ? address :
        (family === 6 ? "["+address+"]" : address) + ":" + port);
    }
    setServers(servers) {
      if (!Array.isArray(servers)) throw argumentTypeError("servers","an instance of Array",servers);
      const list = [];
      servers.forEach((server,i)=>{
        if (typeof server !== "string") throw argumentTypeError("servers["+i+"]","string",server);
        list.push(endpoint(server));
      });
      if (this._handle.pending.size) {
        const why = 'c-ares failed to set servers: "There are pending queries." [' + servers.join(", ") + ']';
        throw Object.assign(new Error(why),{code:"ERR_DNS_SET_SERVERS_FAILED"});
      }
      this._handle.servers = list;
      this._handle.preferred = 0;
    }
    setLocalAddress(ip,second) {
      if (typeof ip !== "string") throw argumentTypeError("ipv4","string",ip);
      const family = net.isIP(ip);
      if (!family) throw ipError(ip);
      if (second !== undefined) {
        if (typeof second !== "string") throw argumentTypeError("ipv6","string",second);
        if (family !== 4 || net.isIP(second) !== 6) throw ipError(second);
        this._handle.local[6] = second;
      }
      this._handle.local[family] = ip;
    }
    cancel() {
      for (const finish of [...this._handle.pending]) finish("ECANCELLED");
    }
  }

  function reverseName(ip) {
    const addr = host.ipFamily(ip,true);
    if (!addr) return;
    if (!addr[0].includes(":")) return addr[0].split(".").reverse().join(".")+".in-addr.arpa";
    return BigInt(addr[1]).toString(16).padStart(32,"0").split("").reverse().join(".")+".ip6.arpa";
  }
  // Reverse address resolution consults local host aliases. An explicit
  // resolvePtr of a DNS name always goes over the wire.
  function aliases(ip) {
    let hosts;
    try { hosts = modules["node:fs"].readFileSync("/etc/hosts","utf8"); } catch { return; }
    const address = host.ipFamily(ip,true)[0];
    const rows = hosts.split("\n").map(line=>line.split("#",1)[0].trim().split(/\s+/));
    const row = rows.find(([key,name])=>name && host.ipFamily(key,true)?.[0] === address);
    if (!row) return;
    const names = new Set();
    for (const [key,name,...rest] of rows) {
      if (name === row[1] || key === row[0]) {
        if (name) names.add(name);
        for (const alias of rest) names.add(alias);
      }
    }
    if (names.size > 1) names.delete(row[1]);
    return [...names];
  }
  function encode(name,kind) {
    let domain = name;
    if (/[^\x00-\x7f]/.test(domain)) {
      domain = modules["node:url"].domainToASCII(domain);
      if (!domain) return;
    }
    if (domain.endsWith(".")) domain = domain.slice(0,-1);
    if (domain.length > 253 || domain.includes("\0")) return;
    const data = Buffer.alloc(17 + domain.length + (domain ? 1 : 0));
    data.writeUInt16BE(host.dnsQueryId(),0);
    data[2] = data[5] = 1;
    let off = 12;
    if (domain) for (const label of domain.split(".")) {
      if (!label || label.length > 63) return;
      data[off++] = label.length;
      data.write(label,off,label.length,"ascii");
      off += label.length;
    }
    data.writeUInt16BE(kinds[kind],off+1);
    data[off+4] = 1;
    return {data,domain:domain.toLowerCase(),kind};
  }

  // A compressed name may point outside its record. Keep the wire cursor
  // bounded by RDLENGTH and visit only earlier labels when following links.
  function decode(msg,q) {
    if (msg.length < 12 || msg[0] !== q.data[0] || msg[1] !== q.data[1]) return;
    const flags = msg.readUInt16BE(2);
    if ((flags & 0xf800) !== 0x8000 || msg.readUInt16BE(4) !== 1) return;
    let pos = 12, end = msg.length;
    function requireBytes(n) {
      if (pos+n > end) throw new RangeError("Incomplete DNS record");
      const start = pos;
      pos += n;
      return start;
    }
    const u8 = () => msg[requireBytes(1)];
    const u16 = () => msg.readUInt16BE(requireBytes(2));
    const u32 = () => msg.readUInt32BE(requireBytes(4));
    function text(n) {
      const start = requireBytes(n);
      return msg.toString("utf8",start,pos);
    }
    const field = () => text(u8());
    function name() {
      let start = pos, p = pos, limit = end, length = 1, jumps = 0;
      const labels = [];
      for (;;) {
        if (p >= limit) throw new RangeError("Incomplete DNS name");
        const size = msg[p++];
        if (!size) {
          if (!jumps) pos = p;
          return labels.join(".");
        }
        if ((size & 192) === 192) {
          if (p >= limit || jumps >= 128) throw new RangeError("Bad DNS pointer");
          const to = ((size & 63)<<8) | msg[p++];
          if (!jumps++) pos = p;
          if (to < 12 || to >= start) throw new RangeError("Bad DNS pointer");
          limit = start;
          start = p = to;
          continue;
        }
        length += size+1;
        if (size > 63 || length > 255 || p+size > limit) throw new RangeError("Bad DNS label");
        labels.push(msg.toString("utf8",p,p+size));
        p += size;
      }
    }
    if (name().toLowerCase() !== q.domain || u16() !== kinds[q.kind] || u16() !== 1) return;
    if (flags & 512) return {truncated:true};
    const rcode = flags & 15;
    if (rcode) return {error:[null,"EFORMERR","ESERVFAIL","ENOTFOUND","ENOTIMP","EREFUSED"][rcode] || "EBADRESP"};
    function record(type,ttl) {
      switch (type) {
        case "A": return {address:[u8(),u8(),u8(),u8()].join("."),ttl,type};
        case "AAAA": {
          const parts = [];
          for (let j=0;j<8;j++) parts.push(u16().toString(16));
          return {address:host.ipFamily(parts.join(":"),true)[0],ttl,type};
        }
        case "CNAME": case "NS": case "PTR": return {value:name(),type};
        case "MX": {
          const priority = u16();
          return {exchange:name(),priority,type};
        }
        case "SRV": {
          const priority = u16(), weight = u16(), port = u16();
          return {name:name(),port,priority,weight,type};
        }
        case "TXT": {
          const entries = [];
          while (pos < end) entries.push(field());
          return {entries,type};
        }
        case "SOA":
          return {nsname:name(),hostmaster:name(),serial:u32(),refresh:u32(),retry:u32(),expire:u32(),minttl:u32()};
        case "CAA": {
          const critical = u8(), tag = field();
          return {critical,type,[tag]:text(end-pos)};
        }
        case "NAPTR": {
          const order = u16(), preference = u16();
          return {flags:field(),service:field(),regexp:field(),replacement:name(),order,preference};
        }
        case "TLSA": {
          const certUsage = u8(), selector = u8(), match = u8();
          const data = msg.buffer.slice(msg.byteOffset+pos,msg.byteOffset+end);
          pos = end;
          return {certUsage,selector,match,data};
        }
      }
    }
    const answers = [], count = msg.readUInt16BE(6);
    // The address ceases to answer the original question when any
    // link of its CNAME chain expires.
    const owners = new Map([[q.domain,Infinity]]);
    for (let i=0;i<count;i++) {
      const owner = name().toLowerCase();
      const type = byCode.get(u16()), cls = u16(), ttl = u32(), size = u16();
      end = pos + size;
      if (end > msg.length) throw new RangeError("Bad DNS record size");
      if (cls === 1 && type && type !== "ANY" && owners.has(owner)) {
        const item = record(type,ttl);
        if (pos !== end) throw new RangeError("Bad DNS record length");
        const lifetime = Math.min(owners.get(owner),ttl);
        if (type === "CNAME") owners.set(item.value.toLowerCase(),lifetime);
        if (q.kind === "ANY") {
          if (type === "SOA" || type === "NAPTR") item.type = type;
          answers.push(item);
        } else if (type === q.kind) {
          if (type === "A" || type === "AAAA")
            answers.push(q.ttl ? {address:item.address,ttl:lifetime} : item.address);
          else if (type === "TXT") answers.push(item.entries);
          else if (type === "CNAME" || type === "NS" || type === "PTR") answers.push(item.value);
          else answers.push(item);
        }
      }
      pos = end;
      end = msg.length;
    }
    if (!answers.length) return {error:"ENODATA"};
    if (q.kind === "ANY") {
      const rank = item => order.indexOf(item.type ?? "TLSA");
      answers.sort((a,b)=>rank(a)-rank(b));
    }
    return {result:q.kind === "SOA" ? answers[0] : answers};
  }

  function run(channel,q,finish) {
    const servers = channel.getServers();
    let socket, timer, attempt = 0;
    function close() {
      clearTimeout(timer);
      const current = socket;
      socket = undefined;
      if (current instanceof dgram.Socket) current.close();
      else current?.destroy();
    }
    function complete(code,result) {
      if (!channel.pending.delete(complete)) return;
      close();
      finish(code,result);
    }
    channel.pending.add(complete);
    if (!q) return proc.nextTick(complete,"EBADNAME");
    if (q.aliases) return proc.nextTick(complete,null,q.aliases);
    if (/(?:^|\.)onion$/i.test(q.domain)) return proc.nextTick(complete,"ENOTFOUND");
    if (!servers.length) return proc.nextTick(complete,"UNKNOWN_ARES_ERROR");
    const first = channel.preferred;
    function send(tcp) {
      if (!channel.pending.has(complete)) return;
      const index = (first+attempt) % servers.length;
      const {address,port,family} = servers[index];
      const localAddress = channel.local[family];
      const timeout = Math.min(channel.maxTimeout,channel.timeout * 2 ** Math.floor(attempt/servers.length));
      let current;
      function retry(code) {
        if (!current || socket !== current) return;
        close();
        if (++attempt < channel.tries * servers.length) proc.nextTick(send,false);
        else complete(code);
      }
      function answer(msg) {
        if (socket !== current) return;
        let reply;
        try { reply = decode(msg,q); }
        catch (err) {
          if (!(err instanceof RangeError)) throw err;
          return complete("EBADRESP");
        }
        if (!reply) return;
        if (reply.truncated && !tcp) {
          close();
          return send(true);
        }
        if (reply.truncated) return complete("EBADRESP");
        if (["ESERVFAIL","ENOTIMP","EREFUSED"].includes(reply.error)) return retry(reply.error);
        channel.preferred = index;
        complete(reply.error,reply.result);
      }
      const failed = err => retry(err.code || "ECONNREFUSED");
      try {
        if (tcp) {
          current = socket = net.createConnection({host:address,port,family,localAddress});
          current.on("error",failed);
          current.once("close",()=>retry("EOF"));
          current.once("connect",()=>{
            if (socket !== current) return;
            const frame = Buffer.alloc(q.data.length+2);
            frame.writeUInt16BE(q.data.length,0);
            q.data.copy(frame,2);
            current.write(frame);
          });
          let prefix = 0, size = 0, bytes = 0, frame;
          current.on("data",chunk=>{
            if (socket !== current) return;
            let i = 0;
            while (prefix < 2 && i < chunk.length) {
              size = size * 256 + chunk[i++];
              prefix++;
            }
            if (prefix < 2) return;
            if (size < 12) return complete("EBADRESP");
            frame ??= Buffer.alloc(size);
            bytes += chunk.copy(frame,bytes,i);
            if (bytes === size) answer(frame);
          });
        } else {
          current = socket = dgram.createSocket("udp"+family);
          current.on("error",failed);
          current.on("message",answer);
          if (localAddress) current.bindSync({address:localAddress});
          current.connectSync(port,address);
          current.send(q.data,err=>{ if (err) failed(err); });
        }
        timer = setTimeout(()=>retry("ETIMEOUT"),timeout);
      } catch (err) {
        if (current) failed(err);
        else complete(err.code || "ECONNREFUSED");
      }
    }
    send(false);
  }

  function failure(code,syscall,hostname) {
    return Object.assign(new Error(syscall+" "+code+" "+hostname),{code,syscall,hostname});
  }
  function install(api,promise) {
    class Resolver extends ResolverBase {
      resolve(name,rrtype,cb) {
        if (!promise && typeof rrtype === "function") { cb = rrtype; rrtype = "A"; }
        if (promise && rrtype === undefined) rrtype = "A";
        if (typeof rrtype !== "string") throw argumentTypeError("rrtype","string",rrtype);
        if (!Object.hasOwn(kinds,rrtype)) throw invalid("The argument 'rrtype' is invalid. Received '"+rrtype+"'");
        return query(this,name,rrtype,undefined,cb);
      }
    }
    function query(resolver,name,kind,options,callback) {
      if (typeof name !== "string") throw argumentTypeError("name","string",name);
      if (!promise) {
        if (typeof options === "function") callback = options;
        if (typeof callback !== "function") throw argumentTypeError("callback","function",callback);
      }
      const reverse = kind === "reverse";
      const syscall = reverse ? "getHostByAddr" : "query"+kind[0]+kind.slice(1).toLowerCase();
      const domain = reverse ? reverseName(name) : name;
      if (domain === undefined) {
        const error = failure("EINVAL",syscall,name);
        if (promise) return Promise.reject(error);
        throw error;
      }
      const q = encode(domain,reverse ? "PTR" : kind);
      if (q && reverse) q.aliases = aliases(name);
      const ttl = !!options?.ttl;
      if (q) q.ttl = ttl;
      const timing = host.dnsTiming();
      const submit = cb => run(resolver._handle,q,bindContext((code,result)=>{
        if (code) return cb(failure(code,syscall,name));
        timing?.(syscall,{host:name,ttl,result});
        cb(null,result);
      }));
      if (promise) return new Promise((resolve,reject)=>{
        submit((err,res)=>err ? reject(err) : resolve(res));
      });
      submit((err,res)=>err ? proc.nextTick(callback,err) : proc.nextTick(callback,null,res));
      return {bindingName:syscall,hostname:name,callback,ttl};
    }
    api.Resolver = Resolver;
    const methods = ["getServers","resolve"];
    for (const kind of [...Object.keys(kinds),"reverse"]) {
      const suffix = kind === "A" ? "4" : kind === "AAAA" ? "6" : kind[0]+kind.slice(1).toLowerCase();
      const method = kind === "reverse" ? kind : "resolve"+suffix;
      Resolver.prototype[method] = function(name,options,callback) {
        return query(this,name,kind,options,callback);
      };
      methods.push(method);
    }
    // Bind exported functions to this channel. References captured by
    // an application before setServers keep the previous channel.
    return resolver => {
      for (const key of methods) api[key] = Resolver.prototype[key].bind(resolver);
    };
  }
  const bindCallbacks = install(dns,false);
  const bindPromises = install(dns.promises,true);
  function replace(servers,includeCallbacks) {
    const resolver = new ResolverBase();
    if (arguments.length) resolver.setServers(servers);
    if (includeCallbacks !== false) bindCallbacks(resolver);
    bindPromises(resolver);
  }
  replace();
  dns.setServers = servers => replace(servers,true);
  dns.promises.setServers = servers => replace(servers,false);
}
