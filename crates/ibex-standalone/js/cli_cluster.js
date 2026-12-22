// @ref LLP 0019.003#44-child-processes — use the normal fork, IPC and
// close paths. The coordinator owns listener names and assigns connections.
export function init(host, handle) {
  const ctx = handle._ctx;
  const {proc, modules, EventEmitter} = ctx;
  const cluster = new EventEmitter();
  const command = "NODE_CLUSTER";
  function send(peer, act, fields = {}, socket, cb) {
    const message = {cmd:command, act, ...fields};
    if (socket) return ctx.sendSocket(peer, message, socket, cb);
    return peer.send(message, cb);
  }
  function Worker(options) {
    if (!new.target) return new Worker(options);
    EventEmitter.call(this);
    this.state = options?.state || "none";
    this.id = options?.id | 0;
    this.exitedAfterDisconnect = undefined;
    const p = options?.process;
    if (p) {
      this.process = p;
      p.on("message", (msg, socket) => this.emit("message", msg, socket));
      p.on("error", (code, signal) => this.emit("error", code, signal));
    }
  }
  Object.setPrototypeOf(Worker, EventEmitter);
  Object.setPrototypeOf(Worker.prototype, EventEmitter.prototype);
  Object.assign(Worker.prototype, {
    send(...args) { return this.process.send(...args); },
    isConnected() { return this.process.connected; },
    isDead() { return this.process.exitCode != null || this.process.signalCode != null; },
    kill(signal) { this.destroy(signal); },
  });
  modules["node:cluster"] = cluster;
  const id = Object.hasOwn(proc.env, "NODE_UNIQUE_ID") && Number(proc.env.NODE_UNIQUE_ID);
  delete proc.env.NODE_UNIQUE_ID;
  const child = !!id && !!proc.connected;
  Object.assign(cluster, {Worker, isWorker:child, isPrimary:!child, isMaster:!child});
  if (child) startWorker(id);
  else startPrimary();

  function startPrimary() {
    const groups = new Map();
    const workers = {};
    const waiters = [];
    const shared = ctx.sharedListeners = new WeakSet();
    const SCHED_NONE = 1, SCHED_RR = 2;
    let requested, policy, next = 0;
    Object.defineProperty(cluster, "schedulingPolicy", {
      enumerable:true, configurable:true,
      get() { return requested ?? (proc.env.NODE_CLUSTER_SCHED_POLICY === "none" ? SCHED_NONE : SCHED_RR); },
      set(value) { requested = value; },
    });
    function setupPrimary(options) {
      policy ??= cluster.schedulingPolicy;
      const settings = {exec:proc.argv[1], args:proc.argv.slice(2), execArgv:ctx.forkExecArgv?.() ?? proc.execArgv,
        silent:false, ...cluster.settings, ...options};
      cluster.settings = settings;
      proc.nextTick(() => cluster.emit("setup", settings));
    }
    function notify(worker, event, state, ...args) {
      worker.state = state;
      worker.emit(event, ...args);
      cluster.emit(event, worker, ...args);
    }
    function remove(worker) {
      delete workers[worker.id];
      if (!Object.keys(workers).length) {
        for (const cb of waiters.splice(0)) proc.nextTick(cb);
      }
    }
    function forget(worker) {
      for (const group of groups.values()) group.leave(worker);
    }
    function control(worker, msg) {
      if (msg?.cmd !== command) return;
      if (msg.act === "online") notify(worker,"online","online");
      if (msg.act === "listening") {
        const {address, addressType, port, fd} = msg;
        notify(worker,"listening","listening",{address,addressType,port,fd});
      }
      if (msg.act === "exitedAfterDisconnect") {
        worker.exitedAfterDisconnect = true;
        send(worker.process,"confirmed");
      }
      if (msg.act === "close") groups.get(msg.key)?.leave(worker, msg.id);
      if (msg.act === "ack") groups.get(msg.key)?.ack(worker, msg);
      if (msg.act === "query" && !worker.exitedAfterDisconnect) {
        const {key, options, id} = msg;
        let group = groups.get(key);
        if (!group) {
          group = open(key, options);
          groups.set(key, group);
        }
        group.join(worker, id);
      }
    }
    function fork(env) {
      setupPrimary();
      const s = cluster.settings;
      const id = ++next;
      const p = modules["node:child_process"].fork(s.exec, s.args, {
        execArgv:s.execArgv, cwd:s.cwd, silent:s.silent, stdio:s.stdio,
        serialization:s.serialization, windowsHide:s.windowsHide, uid:s.uid, gid:s.gid,
        env:{...proc.env, ...env, NODE_UNIQUE_ID:String(id)},
      });
      const worker = new Worker({id, process:p});
      workers[id] = worker;
      worker.on("message", (msg, socket) => cluster.emit("message", worker, msg, socket));
      p.on("internalMessage", msg => control(worker, msg));
      p.once("disconnect", () => {
        forget(worker);
        if (worker.isDead()) remove(worker);
        worker.exitedAfterDisconnect = !!worker.exitedAfterDisconnect;
        notify(worker,"disconnect","disconnected");
      });
      p.once("exit", (code, signal) => {
        forget(worker);
        if (!p.connected) remove(worker);
        worker.exitedAfterDisconnect = !!worker.exitedAfterDisconnect;
        notify(worker,"exit","dead",code,signal);
      });
      proc.nextTick(() => cluster.emit("fork", worker));
      return worker;
    }
    Worker.prototype.destroy = function(signal) { this.process.kill(signal || "SIGTERM"); };
    Worker.prototype.disconnect = function() {
      if (this.exitedAfterDisconnect) return this;
      this.exitedAfterDisconnect = true;
      if (this.isConnected()) send(this.process, "disconnect");
      forget(this);
      remove(this);
      return this;
    };
    function disconnect(cb) {
      const list = Object.values(workers);
      if (typeof cb === "function") {
        if (!list.length) proc.nextTick(cb);
        else waiters.push(cb);
      }
      for (const w of list) if (w.isConnected()) w.disconnect();
    }
    Object.assign(cluster, {workers, settings:{}, setupPrimary, setupMaster:setupPrimary, fork,
      disconnect, SCHED_RR, SCHED_NONE});

    // Keep one outstanding connection per participant until its event
    // loop acknowledges ownership. A closing server can decline a handoff.
    function open(key, options) {
      // @ref LLP 0019.003#44-child-processes — a UDP port always
      // belongs to one kernel socket, independent of TCP scheduling.
      const udp = options.udp;
      const server = udp ? modules["node:dgram"].createSocket({
        type:udp,reuseAddr:options.reuseAddr,ipv6Only:options.ipv6Only,
      }) : modules["node:net"].createServer({pauseOnConnect:true});
      const members = new Map(), waiting = [], free = [];
      const direct = !!udp || policy === SCHED_NONE;
      if (direct) shared.add(server);
      let bound;
      function reply(member) {
        const {worker, id} = member;
        if (!worker.isConnected()) return;
        send(worker.process, "bound", {id, address:bound, direct}, direct && server, err => {
          if (err) leave(worker, id);
        });
      }
      function join(worker, id) {
        const member = {worker, id};
        members.set(worker, member);
        if (bound !== undefined) reply(member);
      }
      function leave(worker, id) {
        const m = members.get(worker);
        if (!m || (id !== undefined && m.id !== id)) return;
        members.delete(worker);
        const i = free.indexOf(m);
        if (i >= 0) free.splice(i,1);
        m.pending?.destroy();
        if (!members.size) {
          groups.delete(key);
          for (const socket of waiting.splice(0)) socket.destroy();
          server.close();
        }
      }
      function drain() {
        while (waiting.length && free.length) {
          const member = free.shift();
          const {worker, id} = member;
          if (!worker.isConnected()) continue;
          member.pending = waiting.shift();
          send(worker.process,"newconn",{key,id},member.pending, err => {
            if (err) leave(worker,id);
          });
        }
      }
      function ack(worker, msg) {
        const m = members.get(worker);
        if (!m || m.id !== msg.id || direct) return;
        if (m.pending) {
          if (msg.accepted) m.pending.destroy();
          else waiting.unshift(m.pending);
          m.pending = undefined;
        }
        if (!msg.accepted) leave(worker, msg.id);
        else if (!msg.busy && !free.includes(m)) free.push(m);
        drain();
      }
      if (!udp) server.on("connection", socket => { waiting.push(socket); drain(); });
      server.on("error", err => {
        groups.delete(key);
        for (const {worker,id} of members.values()) {
          if (worker.isConnected()) send(worker.process, "bound", {id, error:{
            code:err.code, errno:err.errno, syscall:err.syscall, message:err.message,
          }});
        }
      });
      if (options.path) {
        const relative = modules["node:path"].relative(proc.cwd(),options.path);
        if (relative && relative.length < options.path.length) options.path = relative;
      }
      const listening = () => {
        bound = server.address();
        for (const m of members.values()) reply(m);
      };
      if (udp) server.bind(options.port, options.host, listening);
      else server.listen(options, listening);
      return {join, leave, ack};
    }
  }

  function startWorker(id) {
    const worker = cluster.worker = new Worker({id, process:proc, state:"online"});
    const servers = new Map();
    const listeners = ctx.clusterServers = new WeakMap();
    const indexes = new Map();
    let serial = 0;
    function stop(primary, kill) {
      if (worker.exitedAfterDisconnect) return;
      worker.exitedAfterDisconnect = true;
      worker.state = kill ? "destroying" : "disconnecting";
      if (kill) proc.once("disconnect", () => proc.exit(0));
      function finish() {
        if (!proc.connected) return;
        if (primary) proc.disconnect();
        else send(proc,"exitedAfterDisconnect");
      }
      const list = [...servers.values()];
      let pending = list.length;
      if (!pending || kill) return finish();
      for (const {server,udp} of list) {
        if (udp ? !server._closed : server.listening) server.close(() => { if (!--pending) finish(); });
        else if (!--pending) finish();
      }
    }
    Worker.prototype.disconnect = function() { stop(false,false); return this; };
    Worker.prototype.destroy = function() { stop(false,true); };
    proc.once("disconnect", () => {
      worker.emit("disconnect");
      if (!worker.exitedAfterDisconnect) proc.exit(0);
    });
    proc.on("internalMessage", (msg, socket) => {
      if (msg?.cmd !== command) return;
      if (msg.act === "disconnect") return stop(true,false);
      if (msg.act === "confirmed" && proc.connected) return proc.disconnect();
      const {id,key} = msg;
      const entry = servers.get(id);
      if (msg.act === "bound" && !entry?.ready && ctx.isDatagram?.(socket)) return socket.close();
      if (msg.act === "bound" && entry && entry.ready) {
        const ready = entry.ready;
        entry.ready = undefined;
        if (msg.error) {
          ready(Object.assign(new Error(msg.error.message),msg.error));
        } else {
          ready(null, {address:msg.address, token:msg.direct ? -id : id, socket});
        }
      }
      if (msg.act === "newconn" && socket) {
        const accepted = !!entry?.server.listening && socket.accept(id);
        if (!accepted) socket.close();
        // Do not advertise another slot until net.Server has counted
        // this socket. HTTP has its own concurrent connection budget.
        if (accepted && entry.tcp) entry.inFlight = true;
        else send(proc,"ack",{id,key,accepted});
      }
    });
    ctx.clusterListen = (server, transport, options, ready) => {
      if (options.path) options.path = modules["node:path"].resolve(options.path);
      // The Nth listen(0) in each worker denotes the same service.
      const base = JSON.stringify([options.udp, options.path ?? options.host, options.port, !!options.ipv6Only, options.fd]);
      let slots = indexes.get(base);
      if (!slots) indexes.set(base, slots = new Set());
      let index = 0;
      while (slots.has(index)) index++;
      slots.add(index);
      const key = base + ":" + index;
      const id = ++serial;
      // @ref LLP 0019.003#44-child-processes — HTTP inherits net.Server
      // but only the TCP driver calls capacity after accepting a socket.
      const entry = {server, release, capacity, tcp:transport === "tcp", udp:options.udp};
      listeners.set(server,entry);
      servers.set(id,entry);
      function release() {
        if (!servers.delete(id)) return;
        listeners.delete(server);
        slots.delete(index);
        if (!slots.size) indexes.delete(base);
        server.off("listening", bound);
        server.off("close", release);
        if (proc.connected) send(proc,"close",{id,key});
      }
      function capacity(accepted) {
        if (!server.listening || !proc.connected || entry.direct) return;
        if (entry.inFlight && !accepted) return;
        const busy = entry.tcp && !server.dropMaxConnection && server._connections >= server.maxConnections;
        if (entry.inFlight || entry.busy !== busy) send(proc,"ack",{id,key,accepted:true,busy});
        entry.inFlight = false;
        entry.busy = busy;
      }
      function bound() {
        // @ref LLP 0019.003#44-child-processes — an earlier listening
        // callback may already have closed or replaced this binding.
        if (!servers.has(id) || (options.udp && server._closed)) return;
        const local = server.address();
        const address = options.path ?? local?.address;
        const addressType = options.udp || (options.path || !local ? -1 : modules["node:net"].isIP(address));
        worker.state = "listening";
        capacity(false);
        send(proc,"listening",{address, addressType, port:options.path ? -1 : local?.port, fd:options.fd});
      }
      server.once("close", release);
      server.once("listening", bound);
      entry.ready = (err, binding) => {
        if (err) release();
        entry.direct = binding?.token < 0;
        ready(err, binding);
      };
      send(proc,"query",{id,key,options});
    };
    cluster._getServer = (server,options,cb) => ctx.clusterListen(server,options.udp,options,
      (err,binding)=>cb(err || 0,binding?.socket));
    send(proc,"online");
  }
}
