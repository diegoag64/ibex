// Tier 1 FS, Path, OS, URL, and real async child_process shims (`LLP 0019`).

export function init(host, handle) {
  const { Buffer, EventEmitter, Readable, Writable, normEnc, activeChildren, modules, getOsInfo } = handle._ctx;

  // --- node:path (POSIX) ---
  function normalizeArray(parts, allowAboveRoot) {
    const res = [];
    for (let i = 0; i < parts.length; i++) {
      const p = parts[i];
      if (!p || p === ".") continue;
      if (p === "..") {
        if (res.length > 0 && res[res.length - 1] !== "..") res.pop();
        else if (allowAboveRoot) res.push("..");
      } else res.push(p);
    }
    return res;
  }

  function pathNormalize(p) {
    const s = String(p);
    if (s.length === 0) return ".";
    const isAbs = s.startsWith("/");
    const trailingSlash = s.endsWith("/");
    let out = normalizeArray(s.split("/"), !isAbs).join("/");
    if (!out && !isAbs) out = ".";
    if (out && trailingSlash && out !== "/") out += "/";
    return (isAbs ? "/" : "") + out;
  }

  function pathJoin(...args) {
    if (args.length === 2) {
      const a = args[0], b = args[1];
      if (typeof a === "string" && typeof b === "string" && a.length > 0 && b.length > 0) {
        if (!b.includes("/") && b !== "." && b !== ".." && !a.includes("..") && !a.includes("//") && !a.includes("/./")) {
          return a.charCodeAt(a.length - 1) === 47 ? a + b : a + "/" + b;
        }
      }
    }
    const parts = [];
    for (let i = 0; i < args.length; i++) {
      const a = args[i];
      if (typeof a !== "string") throw new TypeError("Path must be a string");
      if (a.length > 0) parts.push(a);
    }
    return parts.length === 0 ? "." : pathNormalize(parts.join("/"));
  }

  function pathResolve(...args) {
    let resolved = "";
    let isAbs = false;
    for (let i = args.length - 1; i >= -1 && !isAbs; i--) {
      const p = i >= 0 ? args[i] : host.cwd();
      if (typeof p !== "string") throw new TypeError("Path must be a string");
      if (!p) continue;
      resolved = p + "/" + resolved;
      isAbs = p.startsWith("/");
    }
    const norm = normalizeArray(resolved.split("/"), !isAbs).join("/");
    return (isAbs ? "/" : "") + norm || (isAbs ? "/" : ".");
  }

  function pathIsAbsolute(p) { return String(p).startsWith("/"); }
  function pathDirname(p) {
    const s = String(p);
    if (s.length === 0) return ".";
    let end = s.length;
    while (end > 1 && s.charCodeAt(end - 1) === 47) end--;
    const idx = s.lastIndexOf("/", end - 1);
    if (idx === -1) return ".";
    if (idx === 0) return "/";
    return s.slice(0, idx);
  }
  function pathBasename(p, ext) {
    const s = String(p);
    let end = s.length;
    while (end > 0 && s.charCodeAt(end - 1) === 47) end--;
    const start = s.lastIndexOf("/", end - 1) + 1;
    let base = s.slice(start, end);
    if (ext && base.endsWith(ext) && base.length >= ext.length) base = base.slice(0, base.length - ext.length);
    return base;
  }
  function pathExtname(p) {
    const base = pathBasename(p);
    const idx = base.lastIndexOf(".");
    return idx <= 0 ? "" : base.slice(idx);
  }
  function pathRelative(from, to) {
    const a = pathResolve(from).split("/").filter(Boolean);
    const b = pathResolve(to).split("/").filter(Boolean);
    let i = 0;
    while (i < a.length && i < b.length && a[i] === b[i]) i++;
    return new Array(a.length - i).fill("..").concat(b.slice(i)).join("/");
  }
  function pathParse(p) {
    const s = String(p);
    const root = s.startsWith("/") ? "/" : "";
    const dir = pathDirname(s);
    const base = pathBasename(s);
    const ext = pathExtname(s);
    const name = ext ? base.slice(0, base.length - ext.length) : base;
    return { root, dir: dir === "." && !s.includes("/") ? "" : dir, base, ext, name };
  }
  function pathFormat(obj) {
    const dir = obj.dir || obj.root || "";
    const base = obj.base || ((obj.name || "") + (obj.ext || ""));
    if (!dir) return base;
    return dir === obj.root ? dir + base : dir + "/" + base;
  }

  const pathMod = {
    sep: "/", delimiter: ":",
    normalize: pathNormalize, join: pathJoin, resolve: pathResolve, isAbsolute: pathIsAbsolute,
    dirname: pathDirname, basename: pathBasename, extname: pathExtname, relative: pathRelative,
    parse: pathParse, format: pathFormat,
  };
  pathMod.posix = pathMod;

  // --- node:os (reads live refreshed osInfo — safe across IBS0 snapshots!) ---
  // @ref LLP 0019.003#3-built-in-identity-and-discovery — share target values
  // without allocating hundreds of properties on every CLI startup.
  function readOnly(raw) {
    for (const key of Object.keys(raw)) {
      Object.defineProperty(raw, key, { writable: false, configurable: false });
    }
    return raw;
  }
  let fsConstants, osConstants, legacyConstants;
  function getFsConstants() {
    if (!fsConstants) fsConstants = readOnly(host.constants("fs"));
    return fsConstants;
  }
  function getOsConstants() {
    if (!osConstants) {
      const values = Object.create(null);
      values.UV_UDP_REUSEADDR = 4;
      values.dlopen = readOnly(host.constants("dlopen"));
      values.errno = readOnly(host.constants("errno"));
      values.signals = Object.freeze(host.constants("signals"));
      values.priority = readOnly(host.constants("priority"));
      osConstants = readOnly(values);
    }
    return osConstants;
  }
  Object.defineProperty(modules, "node:constants", {
    enumerable: true,
    get() {
      if (!legacyConstants) {
        const os = getOsConstants();
        legacyConstants = Object.freeze(Object.assign({}, os.dlopen, os.errno, os.signals,
          os.priority, getFsConstants()));
      }
      return legacyConstants;
    },
  });
  const osMod = {
    get constants() { return getOsConstants(); },
    get EOL() { return getOsInfo().eol; },
    platform: () => getOsInfo().platform,
    arch: () => getOsInfo().arch,
    homedir: () => getOsInfo().homedir,
    tmpdir: () => getOsInfo().tmpdir,
    hostname: () => getOsInfo().hostname,
    type: () => {
      const p = getOsInfo().platform;
      return p === "darwin" ? "Darwin" : p === "win32" ? "Windows_NT" : "Linux";
    },
    cpus: () => [{ model: "cpu", speed: 0, times: { user: 0, nice: 0, sys: 0, idle: 0, irq: 0 } }],
  };

  // --- node:url ---
  function encodeFilePathSegment(seg) {
    return encodeURI(seg)
      .replace(/#/g, "%23")
      .replace(/\?/g, "%3F")
      .replace(/~/g, "%7E");
  }
  function fileURLToPath(u) {
    const url = u instanceof URL ? u : new URL(String(u));
    if (url.protocol !== "file:") {
      const e = new TypeError("The URL must be of scheme file");
      e.code = "ERR_INVALID_URL_SCHEME";
      throw e;
    }
    if (url.hostname && url.hostname !== "localhost") {
      const e = new TypeError('File URL host must be "localhost" or empty');
      e.code = "ERR_INVALID_FILE_URL_HOST";
      throw e;
    }
    if (/%2f/i.test(url.pathname)) {
      const e = new TypeError("File URL path must not include encoded / characters");
      e.code = "ERR_INVALID_FILE_URL_PATH";
      throw e;
    }
    return decodeURIComponent(url.pathname);
  }
  function pathToFileURL(p) {
    const raw = String(p);
    let resolved = pathResolve(raw);
    if (raw.endsWith("/") && resolved !== "/") resolved += "/";
    const encoded = resolved.split("/").map(encodeFilePathSegment).join("/");
    return new URL("file://" + encoded);
  }
  // @ref LLP 0019.003#52-http-client — support both URL objects and legacy options used by HTTP packages.
  function urlToHttpOptions(url) {
    const opts = Object.assign(Object.create(null), url);
    opts.protocol = url.protocol;
    opts.hostname = url.hostname.replace(/^\[|\]$/g, "");
    opts.hash = url.hash;
    opts.search = url.search;
    opts.pathname = url.pathname;
    opts.path = url.pathname + url.search;
    opts.href = url.href;
    if (url.port) opts.port = Number(url.port);
    if (url.username || url.password)
      opts.auth = decodeURIComponent(url.username) + ":" + decodeURIComponent(url.password);
    return opts;
  }
  function formatUrl(input, options = {}) {
    if (typeof input === "string") input = parseUrl(input);
    if (input instanceof URL) {
      const copy = new URL(input.href);
      if (options.auth === false) copy.username = copy.password = "";
      if (options.fragment === false) copy.hash = "";
      if (options.search === false) copy.search = "";
      return copy.href;
    }
    let protocol = input.protocol || "";
    if (protocol && !protocol.endsWith(":")) protocol += ":";
    let hostname = input.hostname || "";
    if (hostname.includes(":") && !hostname.startsWith("[")) hostname = "[" + hostname + "]";
    const host = input.host || (hostname ? hostname + (input.port ? ":" + input.port : "") : "");
    const auth = input.auth ? encodeURIComponent(input.auth).replace(/%3A/ig, ":") + "@" : "";
    let path = (input.pathname || "").replace(/\?/g, "%3F").replace(/#/g, "%23");
    let search = input.search || "";
    if (!search && input.query && typeof input.query === "object")
      search = modules["node:querystring"].stringify(input.query);
    if (search && !search.startsWith("?")) search = "?" + search;
    let hash = input.hash || "";
    if (hash && !hash.startsWith("#")) hash = "#" + hash;
    const slashes = input.slashes || host || protocol === "file:";
    if (slashes && path && !path.startsWith("/")) path = "/" + path;
    return protocol + (slashes ? "//" : "") + auth + host + path + search.replace(/#/g, "%23") + hash;
  }
  class Url {
    constructor() {
      this.protocol = this.slashes = this.auth = this.host = this.port = this.hostname = null;
      this.hash = this.search = this.query = this.pathname = this.path = this.href = null;
    }
    parse(input, parseQueryString, slashesDenoteHost) {
      if (typeof input !== "string") throw Object.assign(new TypeError("Expected a URL string"), {code:"ERR_INVALID_ARG_TYPE"});
      let source = input.trim();
      const authority = slashesDenoteHost && source.startsWith("//");
      if (authority || /^[a-z][a-z0-9+.-]*:\/\//i.test(source)) {
        const url = new URL(authority ? "http:" + source : source);
        this.protocol = authority ? null : url.protocol;
        this.slashes = true;
        this.hostname = url.hostname.replace(/^\[|\]$/g, "");
        this.host = url.host;
        this.port = url.port || null;
        if (url.username || url.password)
          this.auth = decodeURIComponent(url.username) + (url.password ? ":" + decodeURIComponent(url.password) : "");
        source = url.pathname + url.search + url.hash;
        if (!url.search && url.href.endsWith("?")) source += "?";
      } else if (/^[a-z][a-z0-9+.-]*:/i.test(source)) {
        const i = source.indexOf(":") + 1;
        this.protocol = source.slice(0,i).toLowerCase();
        source = source.slice(i);
      }
      const fragment = source.indexOf("#");
      if (fragment >= 0) {
        this.hash = source.slice(fragment);
        source = source.slice(0,fragment);
      }
      const index = source.indexOf("?");
      if (index >= 0) {
        this.search = source.slice(index);
        this.query = this.search.slice(1);
        source = source.slice(0,index);
      }
      if (parseQueryString) this.query = modules["node:querystring"].parse(this.query || "");
      this.pathname = source || null;
      this.path = (source + (this.search || "")) || null;
      this.href = formatUrl(this);
      return this;
    }
    format() { return formatUrl(this); }
    resolve(relative) { return resolveUrl(this.href, relative); }
    resolveObject(relative) { return parseUrl(this.resolve(relative)); }
  }
  function parseUrl(input, parseQueryString, slashesDenoteHost) {
    if (input instanceof Url) return input;
    return new Url().parse(input, parseQueryString, slashesDenoteHost);
  }
  function resolveUrl(base, relative) {
    if (/^[a-z][a-z0-9+.-]*:/i.test(base)) return new URL(relative, base).href;
    const origin = "http://localhost";
    const result = new URL(relative, new URL(base, origin)).href;
    return result.startsWith(origin + "/") ? result.slice(origin.length + (base.startsWith("/") ? 0 : 1)) : result;
  }
  const urlMod = {
    URL: globalThis.URL, URLSearchParams: globalThis.URLSearchParams, fileURLToPath, pathToFileURL,
    Url, parse:parseUrl, format:formatUrl, resolve:resolveUrl, urlToHttpOptions,
    resolveObject(base, relative) { return parseUrl(resolveUrl(base, relative)); },
  };

  // --- node:fs ---
  function parseEncodingOpt(opts) {
    if (typeof opts === "string") return opts;
    if (opts && typeof opts === "object" && opts.encoding) return opts.encoding;
    return null;
  }
  function toPathStr(p) {
    return String(p instanceof URL ? fileURLToPath(p) : p);
  }
  function makeStatObj(raw) {
    return {
      size: raw.size,
      mode: raw.mode,
      uid: raw.uid,
      gid: raw.gid,
      mtimeMs: raw.mtimeMs,
      mtime: new Date(raw.mtimeMs),
      isFile: () => !!raw.isFile,
      isDirectory: () => !!raw.isDirectory,
      isSymbolicLink: () => !!raw.isSymlink,
      isBlockDevice: () => false,
      isCharacterDevice: () => false,
      isFIFO: () => false,
      isSocket: () => false,
    };
  }
  function Dirent(name, parentPath, isF, isD, isS) {
    this.name = name;
    this.parentPath = parentPath;
    this.path = parentPath;
    this._f = isF;
    this._d = isD;
    this._s = isS;
  }
  Dirent.prototype.isFile = function () { return this._f; };
  Dirent.prototype.isDirectory = function () { return this._d; };
  Dirent.prototype.isSymbolicLink = function () { return this._s; };
  Dirent.prototype.isBlockDevice = function () { return false; };
  Dirent.prototype.isCharacterDevice = function () { return false; };
  Dirent.prototype.isFIFO = function () { return false; };
  Dirent.prototype.isSocket = function () { return false; };

  function makeDirent(raw) {
    return new Dirent(raw.name, raw.parentPath, !!raw.isFile, !!raw.isDirectory, !!raw.isSymlink);
  }

  function readFileSync(pathOrFd, opts) {
    const enc = parseEncodingOpt(opts);
    if (pathOrFd !== 0 && enc && normEnc(enc) === "utf8") {
      return host.fsReadFileUtf8(toPathStr(pathOrFd));
    }
    const raw = pathOrFd === 0 ? host.readStdinAll() : host.fsReadFile(toPathStr(pathOrFd));
    const buf = new Buffer(raw.buffer, raw.byteOffset, raw.byteLength);
    return enc ? buf.toString(enc) : buf;
  }
  function writeFileSync(path, data, opts) {
    const enc = parseEncodingOpt(opts);
    if (typeof data === "string" && (!enc || normEnc(enc) === "utf8")) {
      host.fsWriteFile(toPathStr(path), data);
      return;
    }
    const bytes = typeof data === "string" ? Buffer.from(data, enc || "utf8") : Buffer.from(data);
    host.fsWriteFile(toPathStr(path), bytes);
  }
  function appendFileSync(path, data, opts) {
    const enc = parseEncodingOpt(opts);
    if (typeof data === "string" && (!enc || normEnc(enc) === "utf8")) {
      host.fsAppendFile(toPathStr(path), data);
      return;
    }
    const bytes = typeof data === "string" ? Buffer.from(data, enc || "utf8") : Buffer.from(data);
    host.fsAppendFile(toPathStr(path), bytes);
  }
  function existsSync(path) { return host.fsExists(toPathStr(path)); }
  function statSync(path) { return makeStatObj(host.fsStat(toPathStr(path), false)); }
  function lstatSync(path) { return makeStatObj(host.fsStat(toPathStr(path), true)); }
  function readdirSync(path, opts) {
    const withTypes = !!(opts && typeof opts === "object" && opts.withFileTypes);
    const recursive = !!(opts && typeof opts === "object" && opts.recursive);
    return withTypes
      ? host.fsReaddir(toPathStr(path), true, recursive, Dirent.prototype)
      : host.fsReaddir(toPathStr(path), false, recursive);
  }
  function mkdirSync(path, opts) {
    host.fsMkdir(toPathStr(path), !!(opts && typeof opts === "object" && opts.recursive));
  }
  function mkdtempSync(prefix) { return host.fsMkdtemp(String(prefix)); }
  function rmSync(path, opts) {
    host.fsRm(toPathStr(path), !!(opts && opts.recursive), !!(opts && opts.force));
  }
  function unlinkSync(path) { rmSync(path, { recursive: false, force: false }); }
  function realpathSync(path) { return host.fsRealpath(toPathStr(path)); }
  function renameSync(oldPath, newPath) { host.fsRename(toPathStr(oldPath), toPathStr(newPath)); }
  function copyFileSync(src, dest) { host.fsCopyFile(toPathStr(src), toPathStr(dest)); }
  function accessSync(path, mode) {
    mode = mode ?? 0;
    if (typeof mode !== "number" || mode < 0 || mode > 7) {
      const numeric = typeof mode === "number";
      const err = numeric ? new RangeError("Access mode must be between 0 and 7") : new TypeError("Expected numeric mode");
      err.code = numeric ? "ERR_OUT_OF_RANGE" : "ERR_INVALID_ARG_TYPE";
      throw err;
    }
    host.fsAccess(toPathStr(path), mode | 0);
  }
  function fileMode(mode) {
    if (typeof mode === "string" && /^[0-7]+$/.test(mode)) mode = parseInt(mode, 8);
    if (!Number.isInteger(mode) || mode < 0 || mode > 0xffffffff) {
      const err = new TypeError("Invalid file mode");
      err.code = "ERR_INVALID_ARG_VALUE";
      throw err;
    }
    return mode;
  }
  function chmodSync(path, mode) { host.fsChmod(toPathStr(path), fileMode(mode)); }
  function symlinkSync(target, path) { host.fsSymlink(toPathStr(target), toPathStr(path)); }
  function readlinkSync(path) { return host.fsReadlink(toPathStr(path)); }
  function openSync(path, flags = "r", mode = 0o666) {
    const c = getFsConstants();
    const f = flags ?? "r";
    let bits;
    switch (f) {
      case "r": bits = c.O_RDONLY; break;
      case "rs": case "sr": bits = c.O_RDONLY | c.O_SYNC; break;
      case "r+": bits = c.O_RDWR; break;
      case "rs+": case "sr+": bits = c.O_RDWR | c.O_SYNC; break;
      case "w": case "wx": case "xw": case "w+": case "wx+": case "xw+":
      case "a": case "ax": case "xa": case "a+": case "ax+": case "xa+":
      case "as": case "sa": case "as+": case "sa+":
        bits = c.O_CREAT | (f.includes("+") ? c.O_RDWR : c.O_WRONLY)
          | (f.includes("a") ? c.O_APPEND : c.O_TRUNC)
          | (f.includes("x") ? c.O_EXCL : 0) | (f.includes("s") ? c.O_SYNC : 0);
        break;
      default:
        if (!Number.isInteger(f) || f < -2147483648 || f > 2147483647) {
          const err = new TypeError("Invalid file open flags");
          err.code = "ERR_INVALID_ARG_VALUE";
          throw err;
        }
        bits = f;
    }
    return host.fsOpen(toPathStr(path), bits, fileMode(mode ?? 0o666));
  }
  function readSync(fd, buffer, offset = 0, length = buffer.byteLength - offset, position = null) {
    const reqLen = Number(length);
    const raw = host.fsReadFd(fd | 0, reqLen, position == null ? undefined : Number(position));
    const n = Math.min(raw.byteLength, reqLen, buffer.byteLength - offset);
    if (n > 0) buffer.set(raw.subarray(0, n), offset | 0);
    return n;
  }
  function writeSync(fd, data, offsetOrPos, length, position) {
    if (typeof data === "string") {
      const bytes = Buffer.from(data, typeof length === "string" ? length : "utf8");
      const pos = typeof offsetOrPos === "number" ? offsetOrPos : undefined;
      return host.fsWriteFd(fd | 0, bytes, pos);
    }
    const off = typeof offsetOrPos === "number" ? offsetOrPos : 0;
    const len = typeof length === "number" ? length : data.byteLength - off;
    const pos = typeof position === "number" ? position : undefined;
    const view = new Uint8Array(data.buffer, data.byteOffset + off, len);
    return host.fsWriteFd(fd | 0, view, pos);
  }
  function closeSync(fd) { host.fsCloseFd(fd | 0); }
  function fstatSync(fd) { return makeStatObj(host.fsFstat(fd | 0)); }

  function createReadStream(path, opts) {
    const s = new Readable();
    const enc = parseEncodingOpt(opts);
    if (enc) s.setEncoding(enc);
    const chunkSize = (opts && opts.highWaterMark) || 65536;
    Promise.resolve().then(() => {
      try {
        const raw = host.fsReadFile(toPathStr(path));
        const full = new Buffer(raw.buffer, raw.byteOffset, raw.byteLength);
        for (let off = 0; off < full.length; off += chunkSize) {
          const slice = full.slice(off, Math.min(off + chunkSize, full.length));
          s.emit("data", s._encoding ? slice.toString(s._encoding) : slice);
        }
        s._ended = true;
        s.emit("end");
        s.emit("close");
      } catch (e) {
        s.emit("error", e);
      }
    });
    return s;
  }

  function createWriteStream(path, opts) {
    const p = toPathStr(path);
    const chunks = [];
    const w = new Writable();
    w.write = function (chunk, enc, cb) {
      chunks.push(typeof chunk === "string" ? Buffer.from(chunk, typeof enc === "string" ? enc : "utf8") : Buffer.from(chunk));
      const fn = typeof enc === "function" ? enc : cb;
      if (typeof fn === "function") fn();
      return true;
    };
    w.end = function (chunk, enc, cb) {
      if (chunk !== undefined && typeof chunk !== "function") w.write(chunk, enc);
      try {
        const buf = Buffer.concat(chunks);
        if (opts && opts.flags === "a") host.fsAppendFile(p, buf);
        else host.fsWriteFile(p, buf);
        w.emit("finish");
        w.emit("close");
      } catch (e) {
        w.emit("error", e);
      }
      const fn = typeof chunk === "function" ? chunk : typeof enc === "function" ? enc : cb;
      if (typeof fn === "function") fn();
      return w;
    };
    return w;
  }

  function asyncify(fn) {
    return (...args) => new Promise((resolve, reject) => {
      try { resolve(fn(...args)); } catch (e) { reject(e); }
    });
  }

  class FileHandle {
    constructor(fd) { this.fd = fd; this._closed = false; }
    async stat() { return fstatSync(this.fd); }
    async read(buffer, offset = 0, length, position = null) {
      let buf = buffer, off = offset, len = length, pos = position;
      if (buf && !ArrayBuffer.isView(buf) && typeof buf === "object") {
        const o = buf;
        buf = o.buffer || Buffer.alloc(16384);
        off = o.offset ?? 0;
        len = o.length ?? (buf.byteLength - off);
        pos = o.position ?? null;
      } else {
        if (!buf) buf = Buffer.alloc(16384);
        if (len === undefined) len = buf.byteLength - off;
      }
      const bytesRead = readSync(this.fd, buf, off, len, pos);
      return { bytesRead, buffer: buf };
    }
    async write(data, offsetOrPos, length, position) {
      const bytesWritten = writeSync(this.fd, data, offsetOrPos, length, position);
      return { bytesWritten, buffer: data };
    }
    async readFile(opts) {
      const st = fstatSync(this.fd);
      const buf = Buffer.alloc(Math.max(0, st.size));
      let total = 0;
      while (total < buf.length) {
        const n = readSync(this.fd, buf, total, buf.length - total, total);
        if (n <= 0) break;
        total += n;
      }
      const out = total === buf.length ? buf : buf.subarray(0, total);
      const enc = parseEncodingOpt(opts);
      return enc ? out.toString(enc) : out;
    }
    async writeFile(data, opts) {
      const buf = typeof data === "string" ? Buffer.from(data, parseEncodingOpt(opts) || "utf8") : Buffer.from(data);
      writeSync(this.fd, buf, 0, buf.length, 0);
    }
    async close() {
      if (!this._closed) { this._closed = true; closeSync(this.fd); }
    }
  }
  async function openPromise(path, flags, mode) {
    return new FileHandle(openSync(path, flags, mode));
  }

  const fsPromises = {
    get constants() { return getFsConstants(); },
    readFile: asyncify(readFileSync),
    writeFile: asyncify(writeFileSync),
    appendFile: asyncify(appendFileSync),
    stat: asyncify(statSync),
    lstat: asyncify(lstatSync),
    readdir: asyncify(readdirSync),
    mkdir: asyncify(mkdirSync),
    mkdtemp: asyncify(mkdtempSync),
    rm: asyncify(rmSync),
    unlink: asyncify(unlinkSync),
    realpath: asyncify(realpathSync),
    rename: asyncify(renameSync),
    copyFile: asyncify(copyFileSync),
    access: asyncify(accessSync),
    chmod: asyncify(chmodSync),
    symlink: asyncify(symlinkSync),
    readlink: asyncify(readlinkSync),
    open: openPromise,
  };

  const fsMod = {
    get constants() { return getFsConstants(); },
    readFileSync, writeFileSync, appendFileSync, existsSync, statSync, lstatSync,
    readdirSync, mkdirSync, mkdtempSync, rmSync, unlinkSync, realpathSync,
    renameSync, copyFileSync, accessSync, chmodSync, symlinkSync, readlinkSync,
    openSync, readSync, writeSync, closeSync, fstatSync,
    createReadStream, createWriteStream,
    promises: fsPromises,
  };

  // --- node:child_process (real async spawn + improved spawnSync) ---
  function packEnvPairs(envObj) {
    if (!envObj || typeof envObj !== "object") return null;
    const out = [];
    for (const k of Object.keys(envObj)) {
      if (envObj[k] !== undefined) { out.push(k); out.push(String(envObj[k])); }
    }
    return out;
  }

  function spawnSync(cmd, args = [], opts = {}) {
    const argv = Array.isArray(args) ? args.map(String) : [];
    const cwd = opts && opts.cwd ? String(opts.cwd) : "";
    const inherit = opts && opts.stdio === "inherit";
    const input = opts && opts.input !== undefined
      ? (typeof opts.input === "string" ? Buffer.from(opts.input, "utf8") : Buffer.from(opts.input))
      : null;
    const envPairs = opts && opts.env ? packEnvPairs(opts.env) : null;
    const res = host.spawnSync(String(cmd), argv, cwd, inherit, input, envPairs);
    const enc = parseEncodingOpt(opts);
    const outBuf = new Buffer(res.stdout.buffer, res.stdout.byteOffset, res.stdout.byteLength);
    const errBuf = new Buffer(res.stderr.buffer, res.stderr.byteOffset, res.stderr.byteLength);
    return {
      pid: res.pid || 0,
      status: res.status,
      signal: null,
      stdout: enc ? outBuf.toString(enc) : outBuf,
      stderr: enc ? errBuf.toString(enc) : errBuf,
      output: [null, enc ? outBuf.toString(enc) : outBuf, enc ? errBuf.toString(enc) : errBuf],
      error: res.error ? new Error(res.error) : undefined,
    };
  }

  function execFileSync(cmd, args = [], opts = {}) {
    const res = spawnSync(cmd, args, opts);
    if (res.error) throw res.error;
    if (res.status !== 0) {
      const e = new Error(`Command failed: ${cmd} (exit ${res.status})`);
      e.status = res.status; e.stdout = res.stdout; e.stderr = res.stderr;
      throw e;
    }
    return res.stdout;
  }

  function spawn(cmd, args = [], opts = {}) {
    const argv = Array.isArray(args) ? args.map(String) : [];
    const cwd = opts && opts.cwd ? String(opts.cwd) : "";
    const inherit = opts && opts.stdio === "inherit";
    const envPairs = opts && opts.env ? packEnvPairs(opts.env) : null;
    const started = host.spawnAsync(String(cmd), argv, cwd, inherit, envPairs);
    const ch = new EventEmitter();
    ch.pid = started.pid;
    ch.exitCode = null;
    ch.stdout = new Readable();
    ch.stderr = new Readable();
    ch.stdin = new Writable();
    ch.stdin.write = function (chunk, enc, cb) {
      const bytes = typeof chunk === "string"
        ? ((!enc || typeof enc === "function" || normEnc(enc) === "utf8") ? chunk : Buffer.from(chunk, enc))
        : (chunk instanceof Uint8Array ? chunk : Buffer.from(chunk));
      host.childStdinWrite(started.id, bytes);
      const fn = typeof enc === "function" ? enc : cb;
      if (typeof fn === "function") fn();
      return true;
    };
    ch.stdin.end = function (chunk, enc, cb) {
      if (chunk !== undefined && typeof chunk !== "function") ch.stdin.write(chunk, enc);
      host.childStdinEnd(started.id);
      ch.stdin.emit("finish");
      const fn = typeof chunk === "function" ? chunk : typeof enc === "function" ? enc : cb;
      if (typeof fn === "function") fn();
      return ch.stdin;
    };
    ch.kill = (sig) => host.childKill(started.id, sig ? String(sig) : "SIGTERM");
    activeChildren.set(started.id, ch);
    if (started.pid > 0) Promise.resolve().then(() => ch.emit("spawn"));
    return ch;
  }

  const childProcessMod = { spawnSync, execFileSync, spawn };

  modules["node:path"] = pathMod;
  modules["node:path/posix"] = pathMod;
  modules["node:os"] = osMod;
  modules["node:url"] = urlMod;
  modules["node:fs"] = fsMod;
  modules["node:fs/promises"] = fsPromises;
  modules["node:child_process"] = childProcessMod;

  handle._ctx.pathDirname = pathDirname;
  handle._ctx.pathResolve = pathResolve;
  handle._ctx.fileURLToPath = fileURLToPath;
  handle._ctx.pathToFileURL = pathToFileURL;
  handle._ctx.readFileSync = readFileSync;
  if (handle._ctx.proc.argv[1]) {
    globalThis.__ibex_main_url = pathToFileURL(handle._ctx.proc.argv[1]).href;
  }
}
