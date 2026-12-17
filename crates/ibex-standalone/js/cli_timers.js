// @ref LLP 0019.003#4-scheduling — expose one clock to globals, modules
// and promise timers. Rust owns the deadlines and the reference count.
export function init(host, handle) {
  const ctx = handle._ctx;
  const callbacks = ctx.timerCallbacks = new Map();
  const numbers = new Map();
  const state = Symbol("timerState");
  let warnedNegative = false, warnedNaN = false;

  function duration(delay, repeat) {
    if (!ctx.standalone) return Math.max(repeat ? 1 : 0, Number(delay) || 0);
    if (delay === undefined) return 1;
    const ms = +delay;
    if (ms >= 1 && ms <= 2147483647) return ms;
    // Coerce once. Preserve the fractional value on a valid handle.
    const suffix = "\nTimeout duration was set to 1.";
    if (ms > 2147483647) {
      ctx.proc.emitWarning(ms + " does not fit into a 32-bit signed integer." + suffix, "TimeoutOverflowWarning");
    } else if (ms < 0 && !warnedNegative) {
      warnedNegative = true;
      ctx.proc.emitWarning(ms + " is a negative number." + suffix, "TimeoutNegativeWarning");
    } else if (Number.isNaN(ms) && !warnedNaN) {
      warnedNaN = true;
      ctx.proc.emitWarning("NaN is not a number." + suffix, "TimeoutNaNWarning");
    }
    return 1;
  }

  class TimerHandle {
    constructor(id) {
      this._id = id;
      this._refed = true;
      this._destroyed = false;
    }
    [Symbol.dispose]() { cancel(this); }
    ref() { if (!this._refed) { this._refed = true; host.timerSetRef(this._id, true); } return this; }
    unref() { if (this._refed) { this._refed = false; host.timerSetRef(this._id, false); } return this; }
    hasRef() { return this._refed; }
  }
  class Immediate extends TimerHandle {}
  class Timeout extends TimerHandle {
    close() { clearTimeout(this); return this; }
    [Symbol.toPrimitive]() {
      if (!this._destroyed) numbers.set(this._number, this);
      return this._number;
    }
    refresh() {
      const entry = this[state];
      if (!entry || this._idleTimeout < 0 || !this._onTimeout) return this;
      // A new host ID invalidates a notification already in the current
      // batch. Only a completed timer needs a new public ID and context.
      callbacks.delete(this._id);
      host.timerCancel(this._id);
      entry.repeat = this._repeat;
      this._id = host.timerSchedule(this._idleTimeout, !!entry.repeat);
      if (!this._refed) host.timerSetRef(this._id, false);
      if (this._destroyed) this._number = this._id;
      this._destroyed = false;
      register(entry);
      return this;
    }
  }

  // Read the live callback inside the original async context. Refreshing
  // during a callback keeps that context until the final invocation.
  const invokeTimeout = ctx.turn(function() {
    return Reflect.apply(this._onTimeout, this, this._timerArgs || []);
  });
  const invokeImmediate = ctx.turn(function() {
    return Reflect.apply(this._onImmediate, this, this._argv || []);
  });
  function register(entry) {
    const {timer, type} = entry;
    callbacks.set(timer._id, entry);
    if (!entry.fn) {
      const invoke = type === "Immediate" ? invokeImmediate : invokeTimeout;
      entry.fn = ctx.captureCallback?.(invoke, type, true, timer) || invoke;
    }
  }
  function finish(entry) {
    const {timer} = entry;
    callbacks.delete(timer._id);
    timer._destroyed = true;
    if (entry.type === "Immediate") {
      timer._refed = false;
      timer._argv = timer._onImmediate = timer[state] = undefined;
    } else {
      numbers.delete(timer._number);
    }
    const fn = entry.fn;
    entry.fn = undefined;
    if (fn !== invokeTimeout && fn !== invokeImmediate) fn?.destroy?.();
  }
  function cancel(timer) {
    const entry = timer[state];
    if (!entry) return;
    timer[state] = undefined;
    if (entry.type === "Timeout") {
      timer._timerArgs = timer._onTimeout = undefined;
      if (!timer._destroyed) timer._idleTimeout = -1;
    }
    host.timerCancel(timer._id);
    finish(entry);
  }
  function schedule(callback, delay, args, repeat) {
    if (typeof callback !== "function") throw ctx.argumentTypeError("callback", "function", callback);
    const ms = duration(delay, repeat);
    const timer = new Timeout(host.timerSchedule(ms, repeat));
    timer._number = timer._id;
    timer._idleTimeout = ms;
    timer._repeat = repeat ? ms : null;
    timer._onTimeout = callback;
    timer._timerArgs = args.length ? args : undefined;
    register(timer[state] = {timer, type:"Timeout", repeat:timer._repeat});
    return timer;
  }
  function setTimeout(callback, delay, ...args) { return schedule(callback, delay, args, false); }
  function setInterval(callback, delay, ...args) { return schedule(callback, delay, args, true); }
  function setImmediate(callback, ...args) {
    if (typeof callback !== "function") throw ctx.argumentTypeError("callback", "function", callback);
    const timer = new Immediate(host.timerSchedule(0, false));
    timer._onImmediate = callback;
    timer._argv = args.length ? args : undefined;
    register(timer[state] = {timer, type:"Immediate"});
    return timer;
  }
  function clearTimeout(value) {
    const timer = typeof value === "string" || typeof value === "number" ? numbers.get(+value) : value;
    if (timer instanceof Timeout) cancel(timer);
  }
  function clearInterval(value) { clearTimeout(value); }
  function clearImmediate(value) {
    if (value instanceof Immediate && !value._destroyed) cancel(value);
  }

  handle.onTimer = function onTimer(id) {
    const entry = callbacks.get(id);
    if (!entry) return;
    const {timer, fn} = entry;
    if (entry.type === "Immediate") {
      callbacks.delete(id);
      timer._refed = false;
      timer._destroyed = true;
      try { if (timer._onImmediate) fn.call(timer); }
      finally { finish(entry); }
      return;
    }
    if (!timer._onTimeout) return cancel(timer);
    try { fn.call(timer); }
    finally {
      // The callback may have cleared or refreshed this timer. Otherwise
      // Rust already rearmed an unchanged interval at the start of the turn.
      if (timer[state] && timer._id === id) {
        if (!timer._repeat || timer._idleTimeout === -1 || !timer._onTimeout) {
          if (entry.repeat) host.timerCancel(id);
          finish(entry);
        } else if (entry.repeat !== timer._repeat) {
          timer._idleTimeout = timer._repeat;
          timer.refresh();
        }
      }
    }
  };

  const timers = {setTimeout, clearTimeout, setInterval, clearInterval, setImmediate, clearImmediate};
  Object.assign(globalThis, timers);
  // Standalone adds cancellation, scheduler and interval iteration in cli_async.
  const promises = ctx.standalone ? {} : {
    setTimeout(delay = 0, value) { return new Promise(resolve => setTimeout(resolve, delay, value)); },
    setImmediate(value) { return new Promise(resolve => setImmediate(resolve, value)); },
  };
  ctx.modules["node:timers"] = Object.assign(timers, {promises});
  ctx.modules["node:timers/promises"] = promises;
}
