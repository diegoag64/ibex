// @ref LLP 0019.003#44-child-processes — use a separate endpoint for each
// subprocess. Only channel zero receives messages from this process's parent.
export function init(host, handle) {
  const {proc, EventEmitter, activeChildren, bindContext, modules} = handle._ctx;
  const INHERIT = 0, REF = 1, UNREF = 2, SEND = 3, CLOSE = 4, CAN_FORK = 5;
  const RESERVE = 8, RELEASE = 9, CLAIM = 10, ADVANCED = 11, FD = 12, HANGUP = 13;
  const error = (code, message) => Object.assign(new Error(message), {code});
  const invalid = (code, message) => Object.assign(new TypeError(message), {code});
  // The handle belongs to a particular outbound frame, including
  // when the channel is still finishing a previous partial write.
  const sockets = new WeakMap();
  const sharedHttp = handle._ctx.sharedHttp = new WeakSet();
  handle._ctx.sendSocket = (target, message, socket, cb) => {
    if (handle._ctx.isDatagram?.(socket)) return target.send(message, socket, cb);
    sockets.set(message, socket);
    return target.send(message, cb);
  };

  function connect(target, id, fd, onClose) {
    // @ref LLP 0019.003#44-child-processes — use the channel's negotiated
    // format for control messages and handle acknowledgements too.
    const {encode,decode} = host.ipc(id, ADVANCED) ? handle._ctx.advancedIpc :
      {encode:JSON.stringify,decode:JSON.parse};
    const channel = new EventEmitter();
    const incoming = [], queue = [];
    const sources = new Map();
    let nextSource = 0;
    // @ref LLP 0019.003#44-child-processes — a shared sender may
    // close during an upload. Release the receiver after earlier frames.
    function releaseSource(key) {
      const socket = sources.get(key);
      if (!socket) return;
      sources.delete(key);
      sharedHttp.delete(socket);
      const connection = handle._ctx.httpSocketId?.(socket);
      if (connection) host.httpSrvReplay(connection, null);
    }
    let manual = false, pending, backlog = 0, closing = false, awaiting;
    target.connected = true;
    target.channel = channel;
    channel.fd = fd;
    channel.ref = () => { manual = true; if (target.channel) host.ipc(id, REF); };
    channel.unref = () => { manual = true; if (target.channel) host.ipc(id, UNREF); };

    function emit(message, socket) {
      const cmd = message?.cmd;
      if (cmd === "NODE_SOCKET_SOURCE_CLOSED") return releaseSource(message.key);
      if (cmd === "NODE_HANDLE_ACK" || cmd === "NODE_HANDLE_NACK") {
        if (awaiting) {
          const frame = awaiting;
          awaiting = undefined;
          if (cmd === "NODE_HANDLE_NACK" && ++frame.attempts < 4) {
            frame.cb = undefined;
            queue.unshift(frame);
            backlog += frame.payload.length;
          } else host.ipc(id, RELEASE);
          flush();
        }
        return;
      }
      if (cmd === "NODE_HANDLE") {
        if (!socket || !handle._ctx.netTransfer) return acknowledge(false);
        if (message.type === "dgram.Socket" && handle._ctx.receiveDatagram) {
          const family = message.dgramType === "udp4" ? 4 : message.dgramType === "udp6" ? 6 : 0;
          if (!family) return acknowledge(false);
          const udp = handle._ctx.receiveDatagram(message.dgramType,host.ipc(id,CLAIM,family));
          acknowledge(true);
          emit(message.msg,udp);
          return;
        }
        const listener = message.type === "net.Server";
        if (!listener && message.type !== "net.Socket") return acknowledge(false);
        const info = host.ipc(id, CLAIM, listener ? 1 : 0);
        const transferred = handle._ctx.netTransfer.receive(info,listener);
        if (message.sharedHttp && !listener) {
          const key = message.sharedHttp;
          sharedHttp.add(transferred);
          sources.set(key,transferred);
          transferred.once("close",() => sources.delete(key));
        }
        if (message.key && !listener) track(message.key,transferred);
        acknowledge(true);
        emit(message.msg,transferred);
        return;
      }
      if (typeof cmd === "string" && cmd.startsWith("NODE_SOCKET_")) socketControl(message);
      const internal = typeof cmd === "string" && cmd.length > 5 && cmd.startsWith("NODE_");
      if (!internal && !target.listenerCount("message")) incoming.push([message,socket]);
      else target.emit(internal ? "internalMessage" : "message", message, socket);
    }

    // @ref LLP 0019.003#44-child-processes — the listener's local
    // connection count excludes sockets now owned by another process.
    const sent = new Map(), received = new Map();
    // Either peer can exit after the last socket closes but before
    // the final notification. Disconnect also retires the peer.
    function notifyClosed(key) {
      if (target.connected) target.send({cmd:"NODE_SOCKET_ALL_CLOSED",key}, () => {});
    }
    function watch(key, server) {
      if (sent.has(key)) return;
      const counts = [];
      const peer = {
        counts,
        count(cb) {
          counts.push(cb);
          if (target.connected) target.send({cmd:"NODE_SOCKET_GET_COUNT",key});
          else peer.done();
        },
        close() {
          if (target.connected) target.send({cmd:"NODE_SOCKET_NOTIFY_CLOSE",key}, err => {
            if (err) peer.done();
          });
          else peer.done();
        },
        done() {
          if (!sent.delete(key)) return;
          const list = server._workers;
          list.splice(list.indexOf(peer),1);
          for (const cb of counts) cb(error("ERR_CHILD_CLOSED_BEFORE_REPLY","Child closed before reply"));
          server._maybeClose();
        },
      };
      (server._workers ??= []).push(peer);
      sent.set(key,peer);
    }
    function track(key, socket) {
      const group = received.get(key) ?? {count:0, waiting:false};
      received.set(key,group);
      group.count++;
      socket.once("close", () => {
        if (--group.count) return;
        received.delete(key);
        if (group.waiting) notifyClosed(key);
      });
    }
    function socketControl({cmd,key,count}) {
      const group = received.get(key);
      if (cmd === "NODE_SOCKET_ALL_CLOSED") sent.get(key)?.done();
      if (cmd === "NODE_SOCKET_COUNT") sent.get(key)?.counts.shift()?.(null,count);
      if (!target.connected) return;
      if (cmd === "NODE_SOCKET_GET_COUNT")
        target.send({cmd:"NODE_SOCKET_COUNT",key,count:group?.count ?? 0});
      if (cmd === "NODE_SOCKET_NOTIFY_CLOSE") {
        if (group) group.waiting = true;
        else notifyClosed(key);
      }
    }

    // The child can exit without an IPC listener. A pending write keeps
    // its own reference until completion, independent of this setting.
    function update(type) {
      if (!target.channel || (type !== undefined && type !== "message" && type !== "disconnect")) return;
      const listening = target.listenerCount("message");
      if (!id && !manual) host.ipc(id, listening || target.listenerCount("disconnect") ? REF : UNREF);
      if (listening && incoming.length) {
        const batch = incoming.splice(0);
        proc.nextTick(() => { for (const [msg, socket] of batch) emit(msg,socket); });
      }
    }
    for (const method of ["on", "prependListener", "off", "removeAllListeners"]) {
      const original = target[method];
      target[method] = function(type, fn) {
        original.call(this, type, fn);
        update(type);
        return this;
      };
    }
    // once() removes its wrapper via removeListener. Both spellings
    // must update the channel reference after the last subscription.
    target.addListener = target.on;
    target.removeListener = target.off;

    function finish() {
      if (closing || pending || awaiting || target.connected) return;
      closing = true;
      for (const key of sources.keys()) releaseSource(key);
      for (const peer of sent.values()) peer.done();
      host.ipc(id, CLOSE);
      target.channel = null;
      proc.nextTick(() => {
        try { target.emit("disconnect"); }
        finally { onClose(); }
      });
    }
    target.disconnect = function() {
      if (!target.connected) {
        const err = error("ERR_IPC_DISCONNECTED", "IPC channel is already disconnected");
        proc.nextTick(() => target.emit("error", err));
        return;
      }
      target.connected = false;
      finish();
    };

    function complete(cb, err) {
      if (cb) proc.nextTick(cb, err);
      else if (err) proc.nextTick(() => target.emit("error", err));
    }
    // Acknowledgements can pass the handle queue. If both ends send
    // sockets at once, waiting behind our own handle would deadlock.
    function acknowledge(ok) {
      const payload = encode({cmd:ok ? "NODE_HANDLE_ACK" : "NODE_HANDLE_NACK"});
      queue.unshift({payload, control:true, cb:()=>{}});
      backlog += payload.length;
      flush();
    }
    function flush() {
      while (!pending && queue.length && (!awaiting || queue[0].control)) {
        const item = queue.shift();
        backlog -= item.payload.length;
        try {
          const bytes = host.ipc(id, SEND, item.payload, item.socket?._id, item.transfer);
          if (item.transfer) awaiting = item;
          if (bytes) pending = {bytes, cb:item.cb, frame:item};
          else complete(item.cb, null);
        } catch (err) {
          if (item.transfer) host.ipc(id, RELEASE);
          complete(item.cb, err);
        }
      }
      finish();
    }
    target.send = function(message, sendHandle, options, callback) {
      if (typeof sendHandle === "function") {
        callback = sendHandle; sendHandle = options = undefined;
      } else if (typeof options === "function") {
        callback = options; options = undefined;
      }
      if (options !== undefined && (!options || typeof options !== "object" || Array.isArray(options)))
        throw invalid("ERR_INVALID_ARG_TYPE", 'The "options" argument must be of type object');
      let endpoint, listener, datagram;
      if (sendHandle != null) {
        const net = modules["node:net"];
        endpoint = handle._ctx.netTransfer?.serverHandles.get(sendHandle) ?? sendHandle;
        listener = net && endpoint instanceof net.Server;
        datagram = handle._ctx.isDatagram?.(endpoint);
        if (!net || (!listener && !datagram && (!(endpoint instanceof net.Socket) || endpoint.encrypted)))
          throw invalid("ERR_INVALID_HANDLE_TYPE", "This handle type cannot be sent");
      }
      if (message === undefined) throw invalid("ERR_MISSING_ARGS", 'The "message" argument must be specified');
      if (!["string", "number", "boolean", "object"].includes(typeof message))
        throw invalid("ERR_INVALID_ARG_TYPE", 'The "message" argument must be one of type string, object, number, or boolean. Received type ' +
          typeof message + " (" + modules["node:util"].inspect(message) + ")");
      if (callback !== undefined && typeof callback !== "function")
        throw invalid("ERR_INVALID_ARG_TYPE", 'The "callback" argument must be of type function');
      const cb = callback && bindContext(callback);
      if (!target.connected) {
        complete(cb, error("ERR_IPC_CHANNEL_CLOSED", "Channel closed"));
        return false;
      }
      const http = !listener && !datagram && handle._ctx.httpSocketId?.(endpoint);
      const transfer = !!http || !!endpoint?._id && (datagram ? !endpoint._closed : !!endpoint._handle);
      const key = !datagram && !listener && endpoint?.server?._connectionKey;
      const source = http && options?.keepOpen ? ++nextSource : undefined;
      const payload = encode(transfer ? {
        cmd:"NODE_HANDLE", type:datagram ? "dgram.Socket" : listener ? "net.Server" : "net.Socket",
        sharedHttp:source,
        dgramType:datagram ? endpoint.type : undefined, msg:message, key:key || undefined,
      } : message);
      if (transfer) {
        host.ipc(id, RESERVE, http || endpoint._id, datagram ? endpoint._family : 0, !!http);
        if (source) endpoint.once("close", () => {
          if (target.connected) target.send({cmd:"NODE_SOCKET_SOURCE_CLOSED",key:source}, () => {});
        });
        if (key) watch(key,endpoint.server);
        if (!datagram && !listener && !options?.keepOpen) {
          if (http) endpoint.destroy();
          else handle._ctx.netTransfer.detach(endpoint);
        }
      }
      const queued = !!awaiting;
      queue.push({payload, cb, socket:sockets.get(message), transfer, attempts:0});
      backlog += payload.length;
      flush();
      if (queued) return queue.length === 1;
      return (pending?.bytes || 0) + backlog < 128 * 1024;
    };

    return (kind, value) => {
      if (kind === 5) {
        const item = pending;
        pending = null;
        if (value && awaiting === item.frame) {
          host.ipc(id, RELEASE);
          awaiting = undefined;
        }
        complete(item.cb, value);
        flush();
      } else if (value === null) {
        const err = error("ERR_IPC_CHANNEL_CLOSED","Channel closed");
        awaiting = undefined;
        for (const item of queue.splice(0)) complete(item.cb,err);
        if (target.connected) target.disconnect();
        else finish();
      } else if (kind === 6 && target.channel) {
        // Incoming descriptors are scoped to this dispatch. A listener
        // can close a connection before the cluster server receives it.
        let active = true;
        try {
          emit(decode(value), {
            close(cb) {
              if (!active) return;
              active = false;
              host.ipc(id, 7);
              if (cb) proc.nextTick(cb);
            },
            accept(server) {
              if (!active) return false;
              active = false;
              return !!host.ipc(id, 6, server);
            },
          });
        } finally { active = false; }
      } else if (target.channel) {
        emit(decode(value));
      }
    };
  }

  handle._ctx.connectIpc = (child,id,closed) => connect(child,id,host.ipc(id, FD),closed);
  handle._ctx.ipcHungUp = id => host.ipc(id, HANGUP);
  handle._ctx.canFork = () => host.ipc(0, CAN_FORK);
  handle._ctx.restoreIpc = () => {
    const fd = host.ipc(0, INHERIT);
    if (fd >= 0) activeChildren.set(0, connect(proc, 0, fd, () => activeChildren.delete(0)));
  };
  handle._ctx.restoreIpc();
}
