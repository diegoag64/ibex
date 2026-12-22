// @ref LLP 0019.003#51-duplex-tcp — pipe connections and their event
// subscriptions have separate lifetimes from the queues they connect.
export function init(host, handle) {
  const {Stream, Readable, proc} = handle._ctx;

  // @ref LLP 0019.003#47-node-and-web-streams — legacy Stream subclasses
  // emit their own data and may have neither a Readable queue nor resume().
  function listenFirst(stream, handler) {
    if (typeof stream.prependListener === "function") stream.prependListener("error",handler);
    else stream.on("error",handler);
  }
  function hasErrorListener(stream) {
    return typeof stream.listenerCount === "function"
      ? stream.listenerCount("error") > 0 : stream.listeners("error").length > 0;
  }
  Stream.prototype.pipe = function(dest,options) {
    const drain = () => { if (this.readable) this.resume?.(); };
    const data = chunk => {
      if (dest.writable && dest.write(chunk) === false) this.pause?.();
    };
    let done = false;
    const cleanup = () => {
      this.off("data",data).off("end",end).off("close",close).off("error",error);
      this.off("end",cleanup).off("close",cleanup);
      dest.removeListener("drain",drain);
      dest.removeListener("close",cleanup);
      dest.removeListener("error",error);
    };
    function error(err) {
      cleanup();
      if (!hasErrorListener(this)) throw err;
    }
    const end = () => {
      if (!done) { done = true; dest.end(); }
    };
    const close = () => {
      if (!done) { done = true; dest.destroy?.(); }
    };
    if (options?.end !== false && !dest._isStdio)
      this.on("end",end).on("close",close);
    listenFirst(this,error);
    listenFirst(dest,error);
    this.on("data",data).on("end",cleanup).on("close",cleanup);
    dest.on("drain",drain).on("close",cleanup);
    dest.emit("pipe",this);
    return dest;
  };
  class PipeMethods {
    // @ref LLP 0019.003#51-duplex-tcp — connections can repeat, but a
    // destination drains once for all of its outstanding writes.
    pipe(dest, options) {
      const pipes = this._pipes ??= [];
      const waiting = this._waitingWriters ??= new Set();
      pipes.push(dest);
      let active = true, listening = false;
      const drain = () => {
        if (waiting.delete(dest) && !waiting.size && pipes.length && this.listenerCount("data")) this.resume();
      };
      const block = () => {
        if (!active) return;
        if (!listening) {
          listening = true;
          dest.on("drain", drain);
        }
        waiting.add(dest);
        this.pause();
      };
      const data = chunk => {
        let accepted;
        try { accepted = dest.write(chunk); }
        catch (err) {
          if (typeof dest.destroy !== "function") throw err;
          dest.destroy(err);
          return;
        }
        if (accepted === false) block();
      };
      const detach = () => { if (active) this.unpipe(dest); };
      const closeSource = () => { if (!this._eof || this.destroyed) detach(); };
      const end = () => {
        if (!active) return;
        this.off("close",closeSource);
        if (options?.end === false || dest === proc.stdout || dest === proc.stderr ||
            dest._isStdio || typeof dest.end !== "function") detach();
        else dest.end();
      };
      const error = err => {
        detach();
        if (hasErrorListener(dest)) return;
        if (!dest.destroyed && (dest._autoDestroy || dest._readAutoDestroy)) dest.destroy(err);
        else throw err;
      };
      const cleanup = (src, info) => {
        if (src !== this || !info || info.hasUnpiped || !active) return;
        info.hasUnpiped = true;
        active = false;
        this.off("data", data).off("end", end).off("close", closeSource);
        dest.removeListener("unpipe", cleanup);
        dest.removeListener("close", detach);
        dest.removeListener("finish", detach);
        dest.removeListener("error", error);
        if (listening) dest.removeListener("drain", drain);
        if (!this._pipes.includes(dest)) drain();
      };
      dest.on("unpipe", cleanup);
      listenFirst(dest,error);
      dest.once("close", detach).once("finish", detach);
      if (this.readableEnded) proc.nextTick(end);
      else this.once("end", end);
      this.once("close", closeSource).on("data", data);
      dest.emit("pipe", this);
      if (active && dest.writableNeedDrain) block();
      else if (active && !waiting.size && !this.readableFlowing) this.resume();
      return dest;
    }
    unpipe(dest) {
      const pipes = this._pipes;
      if (!pipes?.length) return this;
      const index = dest ? pipes.indexOf(dest) : 0;
      if (index < 0) return this;
      const removed = pipes.splice(index, dest ? 1 : pipes.length);
      const blocked = !pipes.length && this._waitingWriters?.size;
      if (!pipes.length) this.pause();
      for (const target of removed) target.emit("unpipe", this, {hasUnpiped:false});
      // Other data consumers can keep reading after the last blocked
      // pipe detaches. Count them only after removing all pipe listeners.
      if (blocked && !this._waitingWriters.size && this.listenerCount("data")) this.resume();
      return this;
    }
  }
  for (const name of ["pipe","unpipe"])
    Object.defineProperty(Readable.prototype,name,Object.getOwnPropertyDescriptor(PipeMethods.prototype,name));
}
