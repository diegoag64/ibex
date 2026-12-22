// @ref LLP 0019.003#3-built-in-identity-and-discovery — source map state belongs
// to this standalone realm. Only the trusted file loader registers source text.
export function init(host, handle) {
  const {URL} = globalThis;
  const ctx = handle._ctx;
  const {modules, proc, Buffer, pathResolve, fileURLToPath, pathToFileURL, readFileSync, argumentTypeError} = ctx;
  const Module = modules["node:module"];
  installWrapper(Module,ctx);
  const clone = globalThis.structuredClone;
  const maps = new Map();
  const records = new WeakMap();
  let support;

  function object(name, value) {
    if (!value || typeof value !== "object" || Array.isArray(value)) throw argumentTypeError(name, "object", value);
  }
  function setSourceMapsSupport(enabled, options = {}) {
    if (typeof enabled !== "boolean") throw argumentTypeError("enabled", "boolean", enabled);
    object("options", options);
    const {nodeModules = false, generatedCode = false} = options;
    if (typeof nodeModules !== "boolean") throw argumentTypeError("options.nodeModules", "boolean", nodeModules);
    if (typeof generatedCode !== "boolean") throw argumentTypeError("options.generatedCode", "boolean", generatedCode);
    support = Object.freeze(Object.assign(Object.create(null), {enabled, nodeModules, generatedCode}));
  }
  function getSourceMapsSupport() { return support; }
  setSourceMapsSupport(false);
  Object.defineProperty(proc, "sourceMapsEnabled", {
    enumerable:true, configurable:true, get() { return support.enabled; },
  });
  proc.setSourceMapsEnabled = function setSourceMapsEnabled(enabled) {
    setSourceMapsSupport(enabled, {nodeModules:enabled, generatedCode:enabled});
  };

  // ECMA-426 base64 VLQ. Sign is the low bit, with negative zero reserved
  // for INT32_MIN. A group carries five data bits and one continuation bit.
  const digits = new Int8Array(256).fill(-1);
  const alphabet = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
  for (let i = 0; i < alphabet.length; i++) digits[alphabet.charCodeAt(i)] = i;

  // A single bundle can have hundreds of thousands of segments. Keep the
  // seven integer fields in pages, without allocating an object per token.
  class Segments {
    constructor() {
      this.pages = [];
      this.sections = [];
      this.count = 0;
      this.sorted = true;
    }
    add(line, column, section, source, originalLine, originalColumn, name) {
      const index = this.count++;
      if (index >= 1048576) throw new RangeError("Source map exceeds segment limit");
      if (line < this.line || (line === this.line && column < this.column)) this.sorted = false;
      this.line = line;
      this.column = column;
      const i = (index & 255) * 7;
      if (!i) this.pages.push(new Int32Array(7 * 256));
      const page = this.pages[index >>> 8];
      page[i] = line;
      page[i+1] = column;
      page[i+2] = section;
      page[i+3] = source;
      page[i+4] = originalLine;
      page[i+5] = originalColumn;
      page[i+6] = name;
    }
    get(index, field) { return this.pages[index >>> 8][(index & 255) * 7 + field]; }
    find(line, column) {
      // Some emitters move backwards. Only those maps need a sorted index.
      if (!this.sorted && !this.order) {
        this.order = Array.from({length:this.count}, (_,i) => i);
        this.order.sort((a,b) => this.get(a,0) - this.get(b,0) || this.get(a,1) - this.get(b,1));
      }
      let left = 0, right = this.count;
      while (left < right) {
        const mid = (left + right) >>> 1;
        const id = this.order ? this.order[mid] : mid;
        const row = this.get(id,0);
        if (row > line || (row === line && this.get(id,1) > column)) right = mid;
        else left = mid + 1;
      }
      if (!left) return {};
      const id = this.order ? this.order[left - 1] : left - 1;
      const map = this.sections[this.get(id,2)];
      const source = this.get(id,3);
      return {
        generatedLine:this.get(id,0), generatedColumn:this.get(id,1),
        originalSource:map.sources[source],
        originalLine:source < 0 ? undefined : this.get(id,4),
        originalColumn:source < 0 ? undefined : this.get(id,5),
        name:map.names?.[this.get(id,6)],
      };
    }
  }

  function decode(map, line, column, entries, depth = 0) {
    if (depth > 32) throw new RangeError("Too many nested source map sections");
    if (Array.isArray(map.sections)) {
      for (const {map:inner, offset} of map.sections) {
        if (inner) decode(inner, line + offset.line, offset.column + (offset.line ? 0 : column), entries, depth + 1);
      }
      return;
    }
    const section = entries.sections.push(map) - 1;
    const data = Buffer.from(map.mappings);
    let cursor = 0, source = 0, originalLine = 0, originalColumn = 0, name = 0;
    function delta() {
      let n = 0, factor = 1;
      for (let i = 0; i < 7 && cursor < data.length; i++) {
        const digit = digits[data[cursor++]];
        if (digit < 0) break;
        n += (digit & 31) * factor;
        if (digit < 32) {
          if (n > 0xffffffff) break;
          if (n === 1) return -2147483648;
          return (n & 1) ? -(n >>> 1) : (n >>> 1);
        }
        factor *= 32;
      }
      throw new TypeError("Invalid source map VLQ");
    }
    function hasField() { return cursor < data.length && data[cursor] !== 44 && data[cursor] !== 59; }
    while (cursor < data.length) {
      if (data[cursor] === 59) { line++; column = 0; cursor++; continue; }
      if (data[cursor] === 44) { cursor++; continue; }
      column += delta();
      if (!hasField()) {
        entries.add(line, column, section, -1, 0, 0, -1);
        continue;
      }
      source += delta();
      originalLine += delta();
      originalColumn += delta();
      // Node keeps the name accumulator on the final unterminated segment.
      const named = cursor === data.length || hasField();
      if (hasField()) name += delta();
      entries.add(line, column, section, source, originalLine, originalColumn, named ? name : -1);
    }
  }

  class SourceMap {
    constructor(payload, {lineLengths} = {}) {
      object("payload", payload);
      if (!payload.sections && (!payload.sources || typeof payload.mappings !== "string"))
        throw new TypeError("Cannot read properties of undefined (reading 'length')");
      records.set(this, {payload:clone(payload), lengths:Array.isArray(lineLengths) ? lineLengths.slice() : undefined});
    }
    get payload() { return clone(records.get(this).payload); }
    get lineLengths() { return records.get(this).lengths?.slice(); }
    findEntry(lineOffset, columnOffset) {
      const state = records.get(this);
      if (!state.entries) {
        const entries = new Segments();
        try {
          decode(state.payload, 0, 0, entries);
          state.entries = entries;
        } catch { state.entries = new Segments(); }
      }
      return state.entries.find(lineOffset, columnOffset);
    }
    findOrigin(lineNumber, columnNumber) {
      const e = this.findEntry(lineNumber - 1, columnNumber - 1);
      if (!e.originalSource) return {};
      return {name:e.name, fileName:e.originalSource,
        lineNumber:e.originalLine + lineNumber - e.generatedLine,
        columnNumber:e.originalColumn + columnNumber - e.generatedColumn};
    }
  }

  function absoluteSources(payload, base, depth = 0) {
    if (depth > 32) throw new RangeError("Too many nested source map sections");
    if (payload.sections) {
      for (const section of payload.sections) if (section.map) absoluteSources(section.map, base, depth + 1);
    }
    if (!Array.isArray(payload.sources)) return;
    let root = payload.sourceRoot || "";
    if (root && !root.endsWith("/")) root += "/";
    payload.sources = payload.sources.map(source => {
      if (!source) return "";
      return new URL(/^(?:\/|[a-z][a-z\d+.-]*:)/i.test(source) ? source : root + source, base).href;
    });
    payload.sourceRoot = "";
  }

  // @ref LLP 0019.003#6-source-loader — use only local regular files and
  // inline JSON. A bad map must not change whether its module runs.
  function readMap(file, directive) {
    let base = pathToFileURL(file).href;
    let text;
    if (directive.startsWith("data:")) {
      const comma = directive.indexOf(",");
      const mime = directive.slice(5, comma).toLowerCase();
      if (comma < 0 || !/^application\/json(?:;|$)/.test(mime)) return;
      const bytes = directive.slice(comma + 1);
      text = mime.endsWith(";base64") ? Buffer.from(bytes,"base64").toString("utf8") : decodeURIComponent(bytes);
    } else {
      const url = new URL(directive, base);
      if (url.protocol !== "file:") return;
      const path = fileURLToPath(url);
      const stat = modules["node:fs"].statSync(path);
      if (!stat.isFile() || stat.size > 16 * 1024 * 1024) return;
      base = url.href;
      text = readFileSync(path, "utf8");
    }
    const payload = JSON.parse(text.replace(/^\uFEFF/, ""));
    absoluteSources(payload, base);
    return payload;
  }

  ctx.registerSourceMap = function register(file, initializer, info) {
    maps.delete(file);
    if (!support.enabled || (!support.nodeModules && file.includes("/node_modules/"))) return;
    const directive = info(initializer);
    if (!directive) return;
    try {
      const payload = readMap(file, directive);
      if (payload) maps.set(file, {payload, lengths:() => info(initializer, true)});
    } catch { /* Ignore malformed, missing or unreadable map files. */ }
  };

  function findSourceMap(path) {
    if (typeof path !== "string" || !path) return;
    try {
      const key = path.startsWith("file:") ? fileURLToPath(path) : pathResolve(path);
      const entry = maps.get(key);
      if (!entry) return;
      if (!entry.map) {
        entry.map = new SourceMap(entry.payload, {lineLengths:entry.lengths()});
        delete entry.payload;
        delete entry.lengths;
      }
      return entry.map;
    } catch { return undefined; }
  }

  function lookup(frame) {
    if (!frame || !maps.size) return;
    const map = findSourceMap(frame.scriptName);
    const entry = map?.findEntry(frame.lineNumber - 1, frame.columnNumber - 1);
    if (entry?.originalSource) return entry;
  }
  ctx.mapStackFrame = function mapStackFrame(frame) {
    if (!support.enabled) return;
    const entry = lookup(frame);
    if (!entry) return;
    let scriptName = entry.originalSource;
    if (scriptName.startsWith("file:")) {
      try { scriptName = fileURLToPath(scriptName); }
      catch { return; }
    }
    return {...frame, functionName:entry.name || frame.functionName, scriptName,
      lineNumber:entry.originalLine + 1, columnNumber:entry.originalColumn + 1};
  };
  ctx.mapCallSites = function mapCallSites(sites, enabled = support.enabled) {
    if (!enabled || !maps.size) return sites;
    return sites.map(frame => {
      const e = lookup(frame);
      if (!e) return frame;
      return Object.assign(Object.create(null), {
        functionName:e.name || "", scriptName:e.originalSource, lineNumber:e.originalLine + 1,
        column:e.originalColumn + 1, columnNumber:e.originalColumn + 1,
      });
    });
  };
  Object.assign(Module, {SourceMap, findSourceMap, getSourceMapsSupport, setSourceMapsSupport});
}

// @ref LLP 0019.003#6-source-loader — this part of node:module only
// produces text. The file loader alone can compile a changed wrapper.
function installWrapper(Module,ctx) {
  const prefix = "(function (exports, require, module, __filename, __dirname) { ";
  const suffix = "\n});";
  const pair = [prefix,suffix];
  function refresh() {
    ctx.customWrapper = wrapFn !== wrap || parts !== original ||
      Object.getOwnPropertyDescriptor(pair,"0")?.value !== prefix ||
      Object.getOwnPropertyDescriptor(pair,"1")?.value !== suffix;
  }
  const original = new Proxy(pair,{
    defineProperty(target,key,descriptor) {
      const ok = Reflect.defineProperty(target,key,descriptor);
      refresh();
      return ok;
    },
    deleteProperty(target,key) {
      const ok = Reflect.deleteProperty(target,key);
      refresh();
      return ok;
    },
  });
  function wrap(script) { return parts[0] + script + parts[1]; }
  let wrapFn = wrap, parts = original;
  Object.defineProperties(Module,{
    wrap:{get() { return wrapFn; }, set(fn) { wrapFn = fn; refresh(); }},
    wrapper:{get() { return parts; }, set(value) { parts = value; refresh(); }},
  });
}
