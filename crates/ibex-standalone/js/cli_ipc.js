// @ref LLP 0019.003#44-child-processes — use a separate endpoint for each
// subprocess. Only channel zero receives messages from this process's parent.
export function init(host, handle) {
  const {proc, EventEmitter, activeChildren, bindContext, modules} = handle._ctx;
  const INHERIT = 0, REF = 1, UNREF = 2, SEND = 3, CLOSE = 4, CAN_FORK = 5;
  const error = (code, message) => Object.assign(new Error(message), {code});
  const invalid = (code, message) => Object.assign(new TypeError(message), {code});
  // The handle belongs to a particular outbound frame, including
  // when the channel is still finishing a previous partial write.
  const sockets = new WeakMap();
  handle._ctx.sendSocket = (target, message, socket, cb) => {
    sockets.set(message, socket);
    return target.send(message, cb);
  };

  function connect(target, id, fd, onClose) {
    const channel = new EventEmitter();
    const incoming = [], queue = [];
    let manual = false, pending, backlog = 0, closing = false;
    target.connected = true;
    target.channel = channel;
    channel.fd = fd;
    channel.ref = () => { manual = true; if (target.channel) host.ipc(id, REF); };
    channel.unref = () => { manual = true; if (target.channel) host.ipc(id, UNREF); };

    function emit(message, socket) {
      const cmd = message?.cmd;
      const internal = typeof cmd === "string" && cmd.length > 5 && cmd.startsWith("NODE_");
      if (!internal && !target.listenerCount("message")) incoming.push(message);
      else target.emit(internal ? "internalMessage" : "message", message, socket);
    }

    // The child can exit without an IPC listener. A pending write keeps
    // its own reference until completion, independent of this setting.
    function update(type) {
      if (!target.channel || (type !== undefined && type !== "message" && type !== "disconnect")) return;
      const listening = target.listenerCount("message");
      if (!id && !manual) host.ipc(id, listening || target.listenerCount("disconnect") ? REF : UNREF);
      if (listening && incoming.length) {
        const batch = incoming.splice(0);
        proc.nextTick(() => { for (const msg of batch) emit(msg); });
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
      if (closing || pending || target.connected) return;
      closing = true;
      host.ipc(id, CLOSE);
      target.channel = null;
      proc.nextTick(() => {
        target.emit("disconnect");
        onClose();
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
    function flush() {
      while (!pending && queue.length) {
        const item = queue.shift();
        backlog -= item.text.length;
        try {
          const bytes = host.ipc(id, SEND, item.text, item.socket?._id);
          if (bytes) pending = {bytes, cb:item.cb};
          else complete(item.cb, null);
        } catch (err) {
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
      if (sendHandle != null) throw invalid("ERR_INVALID_HANDLE_TYPE", "This handle type cannot be sent");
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
      const text = JSON.stringify(message);
      queue.push({text, cb, socket:sockets.get(message)});
      backlog += text.length;
      flush();
      return (pending?.bytes || 0) + backlog < 128 * 1024;
    };

    return (kind, value) => {
      if (kind === 5) {
        const item = pending;
        pending = null;
        complete(item.cb, value);
        flush();
      } else if (value === null) {
        if (target.connected) target.disconnect();
      } else if (kind === 6 && target.channel) {
        // Incoming descriptors are scoped to this dispatch. A listener
        // can close a connection before the cluster server receives it.
        let active = true;
        try {
          emit(JSON.parse(value), {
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
        emit(JSON.parse(value));
      }
    };
  }

  handle._ctx.connectIpc = connect;
  handle._ctx.canFork = () => host.ipc(0, CAN_FORK);
  handle._ctx.restoreIpc = () => {
    const fd = host.ipc(0, INHERIT);
    if (fd >= 0) activeChildren.set(0, connect(proc, 0, fd, () => activeChildren.delete(0)));
  };
  handle._ctx.restoreIpc();
}
