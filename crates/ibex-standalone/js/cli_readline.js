// @ref LLP 0019.003#47-node-and-web-streams — one line reader per
// interface. Terminal key decoding belongs to the underlying stream.
export function init(host, handle) {
  const {EventEmitter, iterateEvents, modules, proc} = handle._ctx;
  const argumentTypeError = (...args) => handle._ctx.argumentTypeError(...args);
  const {Date} = globalThis;
  const invalid = name => Object.assign(new TypeError("Invalid " + name), {code:"ERR_INVALID_ARG_VALUE"});
  const range = (name, description, n) => Object.assign(new RangeError(
    'The value of "' + name + '" is out of range. It must be ' + description + '. Received ' + n
  ), {code:"ERR_OUT_OF_RANGE"});
  function integer(name, n, min) {
    if (typeof n !== "number") throw argumentTypeError(name, "number", n);
    if (!Number.isInteger(n)) throw range(name, "an integer", n);
    if (n < min) throw range(name, ">= " + min, n);
    return n;
  }
  function checkSignal(signal) {
    if (signal !== undefined && (typeof signal?.aborted !== "boolean" ||
        typeof signal?.addEventListener !== "function"))
      throw argumentTypeError("options.signal", "AbortSignal", signal);
  }
  function watch(signal, fn) {
    if (EventEmitter.addAbortListener) return EventEmitter.addAbortListener(signal, fn);
    signal.addEventListener("abort", fn, {once:true});
    return { [Symbol.dispose]() { signal.removeEventListener("abort", fn); } };
  }

  const setup = Symbol("setup");
  class Reader extends EventEmitter {
    [setup](input, output, completer, terminal) {
      const opts = input?.input ? input : {input, output, completer, terminal};
      const {history = [], historySize = 30, escapeCodeTimeout = 500, tabSize = 8, signal} = opts;
      if (!Array.isArray(history)) throw argumentTypeError("history", "Array", history);
      if (opts.completer !== undefined && typeof opts.completer !== "function") throw invalid("completer");
      if (typeof escapeCodeTimeout !== "number" || Number.isNaN(escapeCodeTimeout)) throw invalid("escapeCodeTimeout");
      checkSignal(signal);
      this.input = opts.input;
      this.output = opts.output;
      this.terminal = opts.terminal === undefined ? !!this.output?.isTTY : !!opts.terminal;
      this.completer = opts.completer;
      this.crlfDelay = Math.max(100, opts.crlfDelay || 100);
      this.escapeCodeTimeout = escapeCodeTimeout;
      this.tabSize = integer("tabSize", tabSize, 1);
      this.history = history;
      this.historySize = integer("historySize", historySize, 0);
      this.historyIndex = -1;
      this.removeHistoryDuplicates = !!opts.removeHistoryDuplicates;
      this.line = "";
      this._prompt = opts.prompt === undefined ? "> " : String(opts.prompt);
      this._buf = "";
      this._cr = null;
      this._onError = err => this.emit("error", err);
      this._onEnd = () => {
        if (this.closed) return;
        const line = this.terminal ? this.line : this._buf;
        this._buf = "";
        if (line) this._deliver(line);
        this.close();
      };
      const stream = this.input;
      stream.on("error", this._onError);
      stream.on("end", this._onEnd);
      if (this.terminal) {
        this.cursor = 0;
        this._onKey = (text, key) => this._key(text, key);
        this._onResize = () => this._refreshLine();
        emitKeypressEvents(stream, this);
        stream.on("keypress", this._onKey);
        stream.setRawMode?.(true);
        this.output?.on?.("resize", this._onResize);
      } else {
        const decoder = new modules["node:string_decoder"].StringDecoder();
        this._onData = chunk => this._readLines(decoder.write(chunk));
        stream.on("data", this._onData);
      }
      if (signal?.aborted) proc.nextTick(() => this.close());
      else if (signal) this._abort = watch(signal, () => this.close());
      stream.resume?.();
    }
    get columns() { return this.output?.columns || Infinity; }
    _readLines(text) {
      if (!text || this.closed) return;
      let start = this._cr !== null && text[0] === "\n" && Date.now() - this._cr <= this.crlfDelay ? 1 : 0;
      this._cr = text.endsWith("\r") ? Date.now() : null;
      // Keep the scan local so a line listener can synchronously write again.
      const boundaries = /\r\n|[\r\n\u2028\u2029]/g;
      boundaries.lastIndex = start;
      let match;
      while ((match = boundaries.exec(text))) {
        const line = this._buf + text.slice(start, match.index);
        this._buf = "";
        start = boundaries.lastIndex;
        this._deliver(line);
      }
      this._buf += text.slice(start);
    }
    _deliver(line) {
      const pending = this._pending;
      if (pending) {
        this._resetQuestion();
        pending.callback.call(this, line);
      } else this.emit("line", line);
    }
    pause() {
      if (!this.paused) {
        this.input.pause?.();
        this.paused = true;
        this.emit("pause");
      }
      return this;
    }
    resume() {
      if (this.paused && !this.closed) {
        this.input.resume?.();
        this.paused = false;
        this.emit("resume");
      }
      return this;
    }
    close() {
      if (this.closed) return;
      this.closed = true;
      const stream = this.input;
      this.pause();
      if (this.terminal) {
        stream.setRawMode?.(false);
        stream.removeListener("keypress", this._onKey);
        this.output?.removeListener?.("resize", this._onResize);
      } else stream.removeListener("data", this._onData);
      stream.removeListener("end", this._onEnd);
      stream.removeListener("error", this._onError);
      this._abort?.[Symbol.dispose]();
      this._resetQuestion();
      this.emit("close");
    }
    [Symbol.dispose]() { this.close(); }
    [Symbol.asyncIterator]() {
      if (!this._iterator) {
        this._iterator = iterateEvents(this, "line", {high:1024, close:["close"], first:true});
        if (this.closed) this._iterator.return();
      }
      return this._iterator;
    }
    setPrompt(text) { this._prompt = String(text); }
    getPrompt() { return this._prompt; }
    prompt(preserveCursor) {
      this.resume();
      if (this.terminal && proc.env.TERM !== "dumb") {
        if (!preserveCursor) this.cursor = 0;
        this._refreshLine();
      } else this._writeToOutput(this._prompt);
    }
    _writeToOutput(text) { if (text) this.output?.write(text); }
    _resetQuestion() {
      if (!this._pending) return;
      this._pending.abort?.[Symbol.dispose]();
      this._prompt = this._pending.prompt;
      this._pending = undefined;
    }
    _ask(query, options, callback, reject) {
      const signal = options?.signal;
      checkSignal(signal);
      const aborted = () => reject?.(Object.assign(new Error("The operation was aborted"),
        {name:"AbortError", code:"ABORT_ERR", cause:signal.reason}));
      if (signal?.aborted) return aborted();
      if (this.closed) throw Object.assign(new Error("readline was closed"), {code:"ERR_USE_AFTER_CLOSE"});
      if (!this._pending) {
        this._pending = {callback, prompt:this._prompt};
        this.setPrompt(query);
        if (signal) this._pending.abort = watch(signal, () => {
          this._resetQuestion();
          this.clearLine();
          aborted();
        });
      }
      this.prompt();
    }
    write(data, key) {
      if (this.closed) return;
      this.resume();
      if (this.terminal) this._key(data, key || {});
      else if (data != null) this._onData(data);
    }
    clearLine() {
      if (this.terminal) {
        this._move(this.line.length);
        this._writeToOutput("\r\n");
        this.line = "";
        this.cursor = this._rows = 0;
      }
    }
    _position(text) {
      const cols = this.columns;
      let row = 0, column = 0;
      for (const ch of modules["node:util"].stripVTControlCharacters(text)) {
        const code = ch.codePointAt(0);
        if (ch === "\n") { row++; column = 0; continue; }
        if (ch === "\t") column += this.tabSize - column % this.tabSize;
        else if (code >= 32 && code !== 127 && !/[\p{Mark}\p{Format}]/u.test(ch)) {
          const wide = code >= 0x1100 && /[\u1100-\u115f\u2e80-\ua4cf\uac00-\ud7a3\uf900-\ufaff\uff01-\uff60\uffe0-\uffe6\p{Extended_Pictographic}]/u.test(ch);
          if (wide && column === cols - 1) { row++; column = 0; }
          column += wide ? 2 : 1;
        }
        if (column >= cols) { row += Math.floor(column / cols); column %= cols; }
      }
      return {cols:column, rows:row};
    }
    getCursorPos() { return this._position(this._prompt + this.line.slice(0, this.cursor)); }
    _refreshLine() {
      if (!this.output) return;
      const pos = this.getCursorPos();
      const text = this._prompt + this.line;
      const end = this._position(text);
      readline.moveCursor(this.output, 0, -(this._rows || 0));
      readline.cursorTo(this.output, 0);
      readline.clearScreenDown(this.output);
      this._writeToOutput(text);
      if (!end.cols) this._writeToOutput(" ");
      readline.cursorTo(this.output, pos.cols);
      readline.moveCursor(this.output, 0, pos.rows - end.rows);
      this._rows = pos.rows;
    }
    _move(cursor) {
      if (this.cursor === cursor) return;
      const old = this.getCursorPos();
      this.cursor = cursor;
      const pos = this.getCursorPos();
      if (old.rows !== pos.rows) this._refreshLine();
      else readline.moveCursor(this.output, pos.cols - old.cols, 0);
    }
    _replace(start, end, text) {
      const append = start === this.line.length;
      this.line = this.line.slice(0, start) + text + this.line.slice(end);
      this.cursor = start + text.length;
      if (!append) this._refreshLine();
      else {
        this._writeToOutput(text);
        if (Number.isFinite(this.columns)) this._rows = this.getCursorPos().rows;
      }
    }
    _accept() {
      const line = this.line;
      if (line.trim() && this.historySize && line !== this.history[0]) {
        if (this.removeHistoryDuplicates) {
          const index = this.history.indexOf(line);
          if (index >= 0) this.history.splice(index, 1);
        }
        this.history.unshift(line);
        if (this.history.length > this.historySize) this.history.pop();
        this.emit("history", this.history);
      }
      this.historyIndex = -1;
      this.clearLine();
      this._deliver(line);
    }
    _history(delta) {
      const next = this.historyIndex + delta;
      if (next < -1 || next >= this.history.length) return;
      if (this.historyIndex === -1) this._draft = this.line;
      this.historyIndex = next;
      this.line = next < 0 ? this._draft : this.history[next];
      this.cursor = this.line.length;
      this._refreshLine();
    }
    _complete(repeat) {
      const before = this.line.slice(0, this.cursor);
      this.pause();
      const done = (err, result) => {
        if (this.closed) return;
        this.resume();
        if (err) { this._writeToOutput("Tab completion error: " + err); return; }
        if (!result) return;
        const [items, partial] = result;
        if (!items.length) return;
        const names = items.filter(Boolean);
        let prefix = names[0] || "";
        for (const item of names) {
          while (prefix && !item.startsWith(prefix)) prefix = prefix.slice(0, -1);
        }
        if (prefix.startsWith(partial) && prefix.length > partial.length) {
          this._replace(this.cursor, this.cursor, prefix.slice(partial.length));
        } else if (repeat) {
          this._writeToOutput("\r\n" + items.join("\r\n") + "\r\n");
          this._refreshLine();
        }
      };
      try {
        if (this.completer.length === 2) this.completer(before, done);
        else {
          const result = this.completer(before);
          if (result?.then) result.then(value => done(null, value), done);
          else done(null, result);
        }
      } catch (err) { done(err); }
    }
    _key(text, key) {
      if (this.closed) return;
      const {name, ctrl, meta} = key;
      const {line, cursor} = this;
      const repeat = this._tab;
      this._tab = name === "tab";
      const skip = this._cr !== null && Date.now() - this._cr <= this.crlfDelay;
      this._cr = null;
      if (name === "return") { this._cr = Date.now(); return this._accept(); }
      if (name === "enter") { if (!skip) this._accept(); return; }
      if (ctrl && name === "c") { if (!this.emit("SIGINT")) this.close(); return; }
      if (ctrl && name === "d" && !line) return this.close();
      if (ctrl && name === "z") { this.emit("SIGTSTP"); return; }
      if (ctrl && name === "l") {
        readline.cursorTo(this.output, 0, 0);
        this._rows = 0;
        return this._refreshLine();
      }
      if (name === "up" || ctrl && name === "p") return this._history(1);
      if (name === "down" || ctrl && name === "n") return this._history(-1);
      if (name === "home" || ctrl && name === "a") return this._move(0);
      if (name === "end" || ctrl && name === "e") return this._move(line.length);
      if (name === "tab" && this.completer) return this._complete(repeat);
      if (ctrl && name === "u") return this._replace(0, cursor, "");
      if (ctrl && name === "k") return this._replace(cursor, line.length, "");
      if (name === "backspace" || ctrl && (name === "h" || name === "w")) {
        const pos = previous(line, cursor, meta || ctrl && name !== "h");
        if (pos !== cursor) this._replace(pos, cursor, "");
        return;
      }
      if (name === "delete" || (ctrl || meta) && name === "d") {
        const pos = next(line, cursor, meta || ctrl && name === "delete");
        if (pos !== cursor) this._replace(cursor, pos, "");
        return;
      }
      if (name === "left" || (ctrl || meta) && name === "b")
        return this._move(previous(line, cursor, meta || ctrl && name === "left"));
      if (name === "right" || (ctrl || meta) && name === "f")
        return this._move(next(line, cursor, meta || ctrl && name === "right"));
      if (ctrl || meta || !text || key.code) return;
      if (typeof text !== "string") text = text.toString();
      // write() accepts a paste spanning multiple lines, with a partial
      // line at either end. Each completed line can synchronously reenter.
      const parts = text.split(/\r\n|[\r\n]/);
      for (let i = 0; i < parts.length; i++) {
        if (i) this._accept();
        if (parts[i]) this._replace(this.cursor, this.cursor, parts[i]);
      }
    }
  }

  function previous(line, pos, word) {
    if (!pos) return 0;
    if (word) return line.slice(0, pos).replace(/(?:\w+|[^\w\s]+)?\s*$/, "").length;
    return pos - (pos >= 2 && line.codePointAt(pos - 2) > 65535 ? 2 : 1);
  }
  function next(line, pos, word) {
    if (pos === line.length) return pos;
    if (word) return pos + /^\s*(?:\w+|[^\w\s]+)?\s*/.exec(line.slice(pos))[0].length;
    return pos + (line.codePointAt(pos) > 65535 ? 2 : 1);
  }
  // The callback API also supports Interface(input) and legacy subclasses
  // that initialize their own instance with Interface.call(this, ...).
  function Interface(input, output, completer, terminal) {
    if (!(this instanceof Interface)) return new Interface(input, output, completer, terminal);
    EventEmitter.call(this);
    this[setup](input, output, completer, terminal);
  }
  Object.setPrototypeOf(Interface, Reader);
  Object.setPrototypeOf(Interface.prototype, Reader.prototype);
  Interface.prototype.question = function question(query, options, callback) {
    if (typeof options === "function") { callback = options; options = undefined; }
    if (typeof callback === "function") this._ask(query, options, callback);
  };
  const PromiseInterface = class Interface extends Reader {
    constructor(...args) {
      super();
      this[setup](...args);
    }
    question(query, options) {
      return new Promise((resolve, reject) => this._ask(query, options, resolve, reject));
    }
  };
  Interface.prototype.question[Symbol.for("nodejs.util.promisify.custom")] = PromiseInterface.prototype.question;

  // @ref LLP 0019.003#4-scheduling — use the TTY cursor encoders for both
  // immediate and batched terminal writes. Rollback discards pending output.
  class Readline {
    constructor(stream, options) {
      if (typeof stream?.write !== "function") throw argumentTypeError("stream", "Writable", stream);
      this._stream = stream;
      this._auto = options?.autoCommit;
      this._queue = [];
    }
    _queueCommand(name, ...args) {
      readline[name]({write:text => {
        if (this._auto) proc.nextTick(() => this._stream.write(text));
        else this._queue.push(text);
      }}, ...args);
      return this;
    }
    cursorTo(x, y) {
      integer("x", x, 0);
      if (y !== undefined) integer("y", y, 0);
      return this._queueCommand("cursorTo", x, y);
    }
    moveCursor(dx, dy) {
      integer("dx", dx, -2147483648);
      integer("dy", dy, -2147483648);
      return this._queueCommand("moveCursor", dx, dy);
    }
    clearLine(dir) {
      if (![-1,0,1].includes(dir)) throw invalid("dir");
      return this._queueCommand("clearLine", dir);
    }
    clearScreenDown() { return this._queueCommand("clearScreenDown"); }
    rollback() { this._queue.length = 0; return this; }
    commit() {
      return new Promise((resolve, reject) => {
        const text = this._queue.join("");
        this.rollback();
        this._stream.write(text, err => err ? reject(err) : resolve());
      });
    }
  }
  const promises = modules["node:readline/promises"] = {
    Interface:PromiseInterface, Readline,
    createInterface(input, output, completer, terminal) {
      return new PromiseInterface(input, output, completer, terminal);
    },
  };
  const readline = modules["node:readline"] = {
    Interface, promises, emitKeypressEvents,
    createInterface:function createInterface(input, output, completer, terminal) {
      return new Interface(input, output, completer, terminal);
    },
  };

  const keyStreams = new WeakMap();
  const arrows = {A:"up", B:"down", C:"right", D:"left", E:"clear", F:"end", H:"home"};
  const functionKeys = {P:"f1", Q:"f2", R:"f3", S:"f4"};
  const numbers = {
    1:"home", 2:"insert", 3:"delete", 4:"end", 5:"pageup", 6:"pagedown", 7:"home", 8:"end",
    11:"f1", 12:"f2", 13:"f3", 14:"f4", 15:"f5", 17:"f6", 18:"f7", 19:"f8",
    20:"f9", 21:"f10", 23:"f11", 24:"f12", 200:"paste-start", 201:"paste-end",
  };
  function escapeKey(sequence, code) {
    const prefix = code.startsWith("[[") ? "[[" : code[0];
    const end = code.slice(-1);
    const [number, mod] = code.slice(prefix.length, -1).split(";");
    const letter = /[A-Za-z]/.test(end);
    // Multi-digit parameters in an ANSI control sequence (for example
    // a color) describe the control itself, not keyboard modifier bits.
    if (letter && mod === undefined && number.length > 1)
      return {sequence, name:"undefined", ctrl:false, meta:false, shift:false, code};
    const bits = Math.max(0, Number(mod ?? (letter ? number : 1)) - 1);
    let ctrl = !!(bits & 4), shift = !!(bits & 1), meta = !!(bits & 10);
    let name;
    if (!letter) {
      name = numbers[number];
      shift ||= end === "$";
      ctrl ||= end === "^";
      code = prefix + number + end;
    } else if (prefix === "[[") {
      if (/[A-E]/.test(end)) name = "f" + (end.charCodeAt(0) - 64);
    } else if (end === "Z") {
      name = "tab";
      shift = true;
    } else if (/[a-e]/.test(end)) {
      name = arrows[end.toUpperCase()];
      shift ||= prefix === "[";
      ctrl ||= prefix === "O";
    } else {
      name = arrows[end] || functionKeys[end];
      code = prefix + end;
    }
    return {sequence, name:name || "undefined", ctrl, meta, shift, code};
  }
  function character(sequence, ch, meta) {
    let name, shift = false, ctrl = false;
    if (ch === "\r") name = "return";
    else if (ch === "\n") name = "enter";
    else if (ch === "\t") name = "tab";
    else if (ch === "\x7f" || ch === "\b") name = "backspace";
    else if (ch === " ") name = "space";
    else if (ch === "\x1b") name = "escape";
    else if (!meta && ch.charCodeAt(0) <= 26) {
      name = String.fromCharCode(ch.charCodeAt(0) + 96);
      ctrl = true;
    } else if (/[a-zA-Z0-9]/.test(ch)) {
      name = ch.toLowerCase();
      shift = ch !== name;
    }
    return {sequence, name, ctrl, meta, shift};
  }
  function emitKeypressEvents(stream, reader) {
    let state = keyStreams.get(stream);
    if (state) { if (reader) state.timeout = reader.escapeCodeTimeout; return; }
    state = {timeout:reader?.escapeCodeTimeout ?? 500};
    keyStreams.set(stream, state);
    const decoder = new modules["node:string_decoder"].StringDecoder();
    let pending = "", timer;
    function send(key) {
      pending = "";
      stream.emit("keypress", key.meta || key.code ? undefined : key.sequence, key);
    }
    function decode(ch) {
      if (!pending && ch !== "\x1b") return send(character(ch, ch, false));
      pending += ch;
      if (pending === "\x1b" || pending === "\x1b\x1b") return;
      const code = pending.slice(pending[1] === "\x1b" ? 2 : 1);
      if (code[0] !== "[" && code[0] !== "O") return send(character(pending, ch, true));
      if (code === "[" || code === "[[" || code === "O") return;
      if (code.length < 16 && /[0-9;]/.test(ch)) return;
      send(escapeKey(pending, code));
    }
    function input(chunk) {
      if (!stream.listenerCount("keypress")) {
        stream.removeListener("data", input);
        stream.on("newListener", attach);
        return;
      }
      if (timer) { clearTimeout(timer); timer = undefined; }
      for (const ch of decoder.write(chunk)) decode(ch);
      if (pending === "\x1b" || pending === "\x1b\x1b") {
        timer = setTimeout(() => send(character(pending, "\x1b", true)), state.timeout);
      }
    }
    function attach(event) {
      if (event !== "keypress") return;
      stream.removeListener("newListener", attach);
      stream.on("data", input);
    }
    if (stream.listenerCount("keypress")) stream.on("data", input);
    else stream.on("newListener", attach);
  }
}
