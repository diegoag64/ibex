// Tier 1 FS, Path, OS, URL, and real async child_process shims (`LLP 0019`).

export function init(host, handle, windowsPaths) {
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
      let p = i >= 0 ? args[i] : host.cwd();
      if (i < 0 && getOsInfo().platform === "win32") p = p.replace(/\\/g, "/").replace(/^[a-z]:/i, "");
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

  const posix = {
    sep: "/", delimiter: ":",
    normalize: pathNormalize, join: pathJoin, resolve: pathResolve, isAbsolute: pathIsAbsolute,
    dirname: pathDirname, basename: pathBasename, extname: pathExtname, relative: pathRelative,
    parse: pathParse, format: pathFormat,
  };
  // Keep the original root spelling for parse and dirname. Resolution uses
  // the canonical device separately so a rooted path can inherit a drive.
  function winParts(value, lexical = false) {
    if (typeof value !== "string") throw new TypeError("Path must be a string");
    const s = value.replace(/\//g, "\\");
    // parse preserves the entire root, but normalization treats the part
    // after a device namespace prefix as ordinary path components.
    if (!lexical && /^\\\\[?.]\\/.test(s)) {
      return { device: s.slice(0, 3), absolute: true, tail: s.slice(4) };
    }
    const unc = /^\\\\([^\\]+)\\+([^\\]+)/.exec(s);
    const device = unc ? "\\\\" + unc[1] + "\\" + unc[2] : /^[a-z]:/i.test(s) ? s.slice(0, 2) : "";
    let end = unc ? unc[0].length : device.length;
    const absolute = !!unc || s[end] === "\\";
    if (s[end] === "\\") end++;
    return { device, absolute, root: value.slice(0, end), tail: s.slice(end) };
  }

  function winNormalize(value) {
    const { device, absolute, tail } = winParts(value);
    let text = normalizeArray(tail.split("\\"), !absolute).join("\\");
    if (!text && !absolute) text = ".";
    if (text && tail.endsWith("\\")) text += "\\";
    // Removing dot segments must not turn a relative name into a drive path.
    if (!device && !absolute && (/^[a-z]:/i.test(text) || /:([\\/]|$)/.test(value))) {
      return ".\\" + text;
    }
    return device + (absolute ? "\\" : "") + text;
  }

  function winJoin(...args) {
    const parts = [];
    for (const p of args) {
      if (typeof p !== "string") throw new TypeError("Path must be a string");
      if (p) parts.push(p);
    }
    if (!parts.length) return ".";
    let joined = parts.join("\\");
    // Only an explicit server in the first argument can start a UNC path.
    if (!/^[\\/]{2}[^\\/]/.test(parts[0])) joined = joined.replace(/^[\\/]+/, "\\");
    return winNormalize(joined);
  }

  function winResolve(...args) {
    let device = "", absolute = false, tail = "";
    for (let i = args.length - 1; i >= -1; i--) {
      let p = i < 0 ? host.cwd() : args[i];
      if (i < 0 && device) {
        const key = device.toUpperCase();
        p = handle._ctx.proc.env["=" + key] || p;
        if (winParts(p).device.toUpperCase() !== key) p = device + "\\";
      }
      const part = winParts(p);
      if (part.device) {
        if (device && part.device.toLowerCase() !== device.toLowerCase()) continue;
        if (!device) device = part.device;
      }
      if (!absolute) {
        tail = part.tail + "\\" + tail;
        absolute = part.absolute;
      }
      if (absolute && device) break;
    }
    return device + (absolute ? "\\" : "") + normalizeArray(tail.split("\\"), !absolute).join("\\") || ".";
  }

  function winRelative(from, to) {
    const dest = winResolve(to);
    const a = winResolve(from).split("\\").filter(Boolean);
    const b = dest.split("\\").filter(Boolean);
    let i = 0;
    while (i < a.length && i < b.length && a[i].toLowerCase() === b[i].toLowerCase()) i++;
    if (!i) return dest;
    return new Array(a.length - i).fill("..").concat(b.slice(i)).join("\\");
  }

  function winBasename(p, suffix) {
    if (typeof p !== "string") throw new TypeError("Path must be a string");
    if (p === suffix) return "";
    const s = p.replace(/^[a-z]:/i, "").replace(/\\/g, "/");
    return pathBasename(s, suffix);
  }

  function winExtname(p) {
    const base = winBasename(p);
    const dot = base.lastIndexOf(".");
    return dot <= 0 || base === ".." ? "" : base.slice(dot);
  }

  function winParse(p) {
    const { root, tail } = winParts(p, true);
    const text = tail.replace(/\\+$/, "");
    const idx = text.lastIndexOf("\\");
    const dir = idx < 0 ? root : p.slice(0, root.length + idx);
    const base = text.slice(idx + 1);
    const ext = winExtname(base);
    return { root, dir, base, ext, name: base.slice(0, base.length - ext.length) };
  }

  function winFormat(obj) {
    const dir = obj.dir || obj.root || "";
    const ext = obj.ext || "";
    const base = obj.base || (obj.name || "") + (ext && !ext.startsWith(".") ? "." : "") + ext;
    return dir && dir !== obj.root ? dir + "\\" + base : dir + base;
  }

  const win32 = {
    sep: "\\", delimiter: ";",
    normalize: winNormalize, join: winJoin, resolve: winResolve,
    isAbsolute: p => winParts(p).absolute, dirname: p => winParse(p).dir || ".",
    basename: winBasename, extname: winExtname, relative: winRelative,
    parse: winParse, format: winFormat,
  };
  posix.posix = win32.posix = posix;
  posix.win32 = win32.win32 = win32;
  const pathMod = (windowsPaths ?? (getOsInfo().platform === "win32")) ? win32 : posix;

  // --- node:os (reads live refreshed osInfo — safe across IBS0 snapshots!) ---
  const osMod = {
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
    const windows = getOsInfo().platform === "win32";
    if (!windows && url.hostname && url.hostname !== "localhost") {
      const e = new TypeError('File URL host must be "localhost" or empty');
      e.code = "ERR_INVALID_FILE_URL_HOST";
      throw e;
    }
    if (/%2f/i.test(url.pathname) || (windows && /%5c/i.test(url.pathname))) {
      const e = new TypeError("File URL path must not include encoded separators");
      e.code = "ERR_INVALID_FILE_URL_PATH";
      throw e;
    }
    const path = decodeURIComponent(url.pathname);
    if (!windows) return path;
    if (url.hostname) return "\\\\" + url.hostname + path.replace(/\//g, "\\");
    if (!/^\/[A-Za-z]:\//.test(path)) {
      const e = new TypeError("File URL path must be absolute");
      e.code = "ERR_INVALID_FILE_URL_PATH";
      throw e;
    }
    return path.slice(1).replace(/\//g, "\\");
  }
  // @ref LLP 0022#22-in-process-ibex-run-fixed-stub-lookup-and-shared-aot-linker — Windows entry URLs
  function windowsPathParts(value) {
    const path = value.replace(/\\/g, "/").replace(/^\/\/\?\/UNC\//i, "//").replace(/^\/\/\?\//, "");
    if (path.startsWith("//")) {
      const share = /^\/\/([^/]+)\/+([^/]*)/.exec(path);
      if (!share) throw new TypeError("Invalid UNC path");
      return { root: "//" + share[1] + "/" + share[2], tail: path.slice(share[0].length) };
    }
    const drive = /^[A-Za-z]:/.test(path) ? path.slice(0, 2) : "";
    return { root: drive, tail: path.slice(drive.length) };
  }
  function windowsFilePath(raw) {
    let { root, tail } = windowsPathParts(raw);
    if (!tail && root.startsWith("//")) return root;
    const rooted = tail.startsWith("/");
    if (!root || !rooted) {
      // A leading slash inherits only the root. C:foo is relative to the cwd on drive C.
      let base = windowsPathParts(host.cwd());
      if (root && root.toUpperCase() !== base.root.toUpperCase()) {
        base = windowsPathParts(handle._ctx.proc.env["=" + root.toUpperCase()] || root + "/");
      }
      if (!root) root = base.root;
      if (!rooted) tail = base.tail + "/" + tail;
    }
    // Keep the share outside dot-segment normalization so ".." cannot remove it.
    const path = normalizeArray(tail.split("/"), false).join("/");
    return root + "/" + path + (path && /[\\/]$/.test(raw) ? "/" : "");
  }
  function pathToFileURL(p) {
    const raw = String(p);
    if (getOsInfo().platform === "win32") {
      // Drive letters belong in the path. Only UNC paths supply a URL host.
      const path = windowsFilePath(raw);
      const prefix = path.startsWith("//") ? "file:" : "file:///";
      return new URL(prefix + path.split("/").map(encodeFilePathSegment).join("/"));
    }
    let resolved = pathResolve(raw);
    if (raw.endsWith("/") && resolved !== "/") resolved += "/";
    const encoded = resolved.split("/").map(encodeFilePathSegment).join("/");
    return new URL("file://" + encoded);
  }
  const urlMod = { URL: globalThis.URL, URLSearchParams: globalThis.URLSearchParams, fileURLToPath, pathToFileURL };

  // --- node:fs ---
  function parseEncodingOpt(opts) {
    if (typeof opts === "string") return opts;
    if (opts && typeof opts === "object" && opts.encoding) return opts.encoding;
    return null;
  }
  function toPathStr(p) {
    return handle._ctx.expandDrivePath(String(p instanceof URL ? fileURLToPath(p) : p));
  }
  // VFS lookup needs the original spelling. Only the disk fallback may
  // expand a drive-relative name into an absolute path.
  function readPath(op, p, ...args) {
    const raw = String(p instanceof URL ? fileURLToPath(p) : p);
    const disk = handle._ctx.expandDrivePath(raw);
    return disk === raw ? op(raw, ...args) : op(raw, ...args, disk);
  }
  function makeStatObj(raw) {
    return {
      size: raw.size,
      mode: raw.mode,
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
      return readPath(host.fsReadFileUtf8, pathOrFd);
    }
    const raw = pathOrFd === 0 ? host.readStdinAll() : readPath(host.fsReadFile, pathOrFd);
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
  function existsSync(path) { return readPath(host.fsExists, path); }
  function statSync(path) { return makeStatObj(readPath(host.fsStat, path, false)); }
  function lstatSync(path) { return makeStatObj(readPath(host.fsStat, path, true)); }
  function readdirSync(path, opts) {
    const withTypes = !!(opts && typeof opts === "object" && opts.withFileTypes);
    const recursive = !!(opts && typeof opts === "object" && opts.recursive);
    return readPath(host.fsReaddir, path, withTypes, recursive, Dirent.prototype);
  }
  function mkdirSync(path, opts) {
    host.fsMkdir(toPathStr(path), !!(opts && typeof opts === "object" && opts.recursive));
  }
  function mkdtempSync(prefix) { return host.fsMkdtemp(toPathStr(prefix)); }
  function rmSync(path, opts) {
    host.fsRm(toPathStr(path), !!(opts && opts.recursive), !!(opts && opts.force));
  }
  function unlinkSync(path) { rmSync(path, { recursive: false, force: false }); }
  function realpathSync(path) { return readPath(host.fsRealpath, path); }
  function renameSync(oldPath, newPath) { host.fsRename(toPathStr(oldPath), toPathStr(newPath)); }
  function copyFileSync(src, dest) { host.fsCopyFile(toPathStr(src), toPathStr(dest)); }
  function accessSync(path, mode = 0) { readPath(host.fsAccess, path, mode | 0); }
  function chmodSync(path, mode) {
    if (typeof mode === "string" && /^[0-7]+$/.test(mode)) mode = parseInt(mode, 8);
    if (!Number.isInteger(mode) || mode < 0 || mode > 0xffffffff) {
      const e = new TypeError("Expected an unsigned integer or an octal mode string");
      e.code = typeof mode === "number" ? "ERR_OUT_OF_RANGE" : "ERR_INVALID_ARG_TYPE";
      throw e;
    }
    host.fsChmod(toPathStr(path), mode);
  }
  function symlinkSync(target, path, type) {
    if (type != null && type !== "file" && type !== "dir" && type !== "junction") {
      const e = new TypeError("Expected symlink type file, dir or junction");
      e.code = "ERR_FS_INVALID_SYMLINK_TYPE";
      throw e;
    }
    host.fsSymlink(toPathStr(target), toPathStr(path), type ?? "");
  }
  function readlinkSync(path) { return host.fsReadlink(toPathStr(path)); }
  function openSync(path, flags = "r") { return host.fsOpen(toPathStr(path), String(flags)); }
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
        const raw = readPath(host.fsReadFile, path);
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
  async function openPromise(path, flags = "r") {
    return new FileHandle(openSync(path, flags));
  }

  const fsPromises = {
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
    constants: { F_OK: 0, R_OK: 4, W_OK: 2, X_OK: 1 },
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
    const keys = Object.keys(envObj);
    const seen = getOsInfo().platform === "win32" ? new Set() : null;
    const unicode = [];
    if (seen) keys.sort();
    for (const k of keys) {
      if (seen) {
        // Full Unicode uppercasing merges distinct Windows names such as sharp S and SS.
        if (/^[\x00-\x7f]*$/.test(k)) {
          const name = k.toUpperCase();
          if (seen.has(name)) continue;
          seen.add(name);
        } else {
          if (unicode.some(name => host.envNamesEqual(name, k))) continue;
          unicode.push(k);
        }
      }
      if (envObj[k] !== undefined) { out.push(k); out.push(String(envObj[k])); }
    }
    return out;
  }

  function spawnSync(cmd, args = [], opts = {}) {
    if (args && typeof args === "object" && !Array.isArray(args)) opts = args;
    const argv = Array.isArray(args) ? args.map(String) : [];
    const cwd = opts && opts.cwd ? String(opts.cwd) : "";
    const inherit = opts && opts.stdio === "inherit";
    const input = opts && opts.input !== undefined
      ? (typeof opts.input === "string" ? Buffer.from(opts.input, "utf8") : Buffer.from(opts.input))
      : null;
    const envPairs = packEnvPairs((opts && opts.env) || handle._ctx.changedEnv());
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
    if (args && typeof args === "object" && !Array.isArray(args)) opts = args;
    const argv = Array.isArray(args) ? args.map(String) : [];
    const cwd = opts && opts.cwd ? String(opts.cwd) : "";
    const inherit = opts && opts.stdio === "inherit";
    const envPairs = packEnvPairs((opts && opts.env) || handle._ctx.changedEnv());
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

  modules["node:path"] = Object.assign({}, pathMod, { default: pathMod });
  modules["node:path/posix"] = Object.assign({}, posix, { default: posix });
  modules["node:path/win32"] = Object.assign({}, win32, { default: win32 });
  modules["node:os"] = Object.assign({}, osMod, { default: osMod });
  modules["node:url"] = Object.assign({}, urlMod, { default: urlMod });
  modules["node:fs"] = Object.assign({}, fsMod, { default: fsMod });
  modules["node:fs/promises"] = Object.assign({}, fsPromises, { default: fsPromises });
  modules["node:child_process"] = Object.assign({}, childProcessMod, { default: childProcessMod });

  handle._ctx.pathDirname = pathMod.dirname;
  handle._ctx.pathResolve = pathMod.resolve;
  handle._ctx.fileURLToPath = fileURLToPath;
  handle._ctx.pathToFileURL = pathToFileURL;
  handle._ctx.readFileSync = readFileSync;
  if (handle._ctx.proc.argv[1]) {
    globalThis.__ibex_main_url = pathToFileURL(handle._ctx.proc.argv[1]).href;
  }
}
