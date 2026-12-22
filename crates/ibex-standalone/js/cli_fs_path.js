// Tier 1 FS, Path, OS and URL shims (`LLP 0019`).

export function init(host, handle) {
  const {Date, ReadableStream, URL} = globalThis;
  const dateNow = Date.now;
  const {setPrototypeOf} = Object;
  const { Buffer, EventEmitter, normEnc, modules, getOsInfo } = handle._ctx;
  const fileBufferPrototype = Buffer?.prototype;

  // @ref LLP 0019.003#31-paths — both dialects are lexical on every host.
  function received(value) {
    if (value == null) return String(value);
    if (typeof value === "object" && value.constructor) return "an instance of " + value.constructor.name;
    return "type " + typeof value + " (" + modules["node:util"].inspect(value) + ")";
  }
  function pathString(s, key = "path") {
    if (typeof s !== "string") throw Object.assign(
      new TypeError('The "' + key + '" argument must be of type string'), {code:"ERR_INVALID_ARG_TYPE"});
    return s;
  }
  function components(tail, sep, absolute) {
    if (sep === "/" && host.pathComponents) {
      const result = host.pathComponents(tail,absolute);
      if (result !== undefined) return result;
    }
    const out = [];
    for (const part of tail.split(sep)) {
      if (!part || part === ".") continue;
      if (part !== "..") out.push(part);
      else if (out.length && out[out.length-1] !== "..") out.pop();
      else if (!absolute) out.push(part);
    }
    return out.join(sep);
  }
  function extension(base) {
    const dot = base.lastIndexOf(".");
    return dot <= 0 || base === ".." ? "" : base.slice(dot);
  }
  function hasDrive(s) {
    if (s[1] !== ":") return false;
    const letter = s.charCodeAt(0) | 32;
    return letter >= 97 && letter <= 122;
  }
  const deviceName = /^(?:CON|PRN|AUX|NUL|COM[1-9]|LPT[1-9]):/i;
  function namespace(s) { return s.startsWith("\\\\?\\") || s.startsWith("\\\\.\\"); }

  function pathDialect(win) {
    const sep = win ? "\\" : "/";
    const convert = win ? s => s.replaceAll("/", "\\") : s => s;
    const key = win ? s => s.toLowerCase() : s => s;
    // Preserve raw offsets for dirname/parse. Only normalize and resolve
    // collapse repeated separators or replace forward slashes.
    function rootOf(s) {
      if (win && hasDrive(s)) {
        const absolute = s[2] === sep;
        return {device:s.slice(0,2), absolute, end:absolute ? 3 : 2};
      }
      if (win && s.startsWith("\\\\") && s[2] !== sep) {
        const hostEnd = s.indexOf(sep,2);
        if (hostEnd > 2) {
          let start = hostEnd;
          while (s[start] === sep) start++;
          if (start < s.length) {
            const shareEnd = s.indexOf(sep,start);
            const share = shareEnd < 0 ? s.slice(start) : s.slice(start,shareEnd);
            return {device:s.slice(0,hostEnd) + sep + share, absolute:true,
              end:shareEnd < 0 ? s.length : shareEnd + 1};
          }
        }
      }
      const absolute = s[0] === sep;
      return {device:"", absolute, end:absolute ? 1 : 0};
    }
    // @ref LLP 0019.003#31-paths — a POSIX path without repeated slashes
    // or possible dot components already has its normalized spelling.
    function simple(s) {
      return s && s[0] !== "." && !s.includes("//") && !s.includes("/.");
    }
    function normalize(input) {
      const s = convert(pathString(input));
      if (!win && simple(s)) return s;
      const root = rootOf(s);
      let {device, absolute, end} = root;
      // Device namespaces allow the first segment after the prefix to change.
      if (namespace(device)) {
        device = device.slice(0,3);
        end = 4;
      }
      if (win && !absolute && !device) {
        const prefix = deviceName.exec(s);
        if (prefix) {
          const rest = s.slice(prefix[0].length);
          const reduced = components(rest,sep,false) || ".";
          return ".\\" + prefix[0] + reduced + (rest.endsWith(sep) ? sep : "");
        }
      }
      let tail = components(s.slice(end), sep, absolute);
      if (!tail && !absolute) tail = ".";
      if (tail && s.endsWith(sep)) tail += sep;
      // A relative input must stay relative even if reducing '..' exposes a drive.
      if (win && !absolute && !device &&
          (hasDrive(tail) || tail.endsWith(":") || tail.includes(":\\"))) tail = ".\\" + tail;
      return device + (absolute ? sep : "") + tail;
    }
    function join(...parts) {
      let count = 0;
      for (let i = 0; i < parts.length; i++) {
        if (pathString(parts[i])) {
          if (count !== i) parts[count] = parts[i];
          count++;
        }
      }
      if (!count) return ".";
      if (count !== parts.length) parts.length = count;
      let joined = parts.join(sep);
      // A DOS device in an argument is opaque to Windows path joining.
      if (win && parts.some(part => deviceName.test(part))) return convert(joined);
      if (win && !/^[\\/]{2}[^\\/]/.test(parts[0])) joined = joined.replace(/^[\\/]{2,}/, sep);
      return normalize(joined);
    }
    function resolve(...parts) {
      let tail = "", absolute = false, device = "";
      for (let i = parts.length - 1; i >= -1; i--) {
        let s;
        if (i >= 0) s = pathString(parts[i]);
        else {
          s = handle._ctx.proc.cwd();
          if (win && device && hasDrive(device)) s = handle._ctx.proc.env["=" + device.toUpperCase()] || s;
          if (!win && getOsInfo().platform === "win32") s = s.replaceAll("\\","/").replace(/^[a-z]:/i,"");
        }
        if (!s) continue;
        if (!win) {
          tail = tail ? s + "/" + tail : s;
          if (s[0] !== "/") continue;
          if (simple(tail)) return tail.length > 1 && tail.endsWith("/") ? tail.slice(0,-1) : tail;
          return "/" + components(tail,sep,true);
        }
        s = convert(s);
        const root = rootOf(s);
        if (root.device && device && key(root.device) !== key(device)) {
          if (i < 0) absolute = true;
          continue;
        }
        device ||= root.device;
        if (!absolute) {
          tail = s.slice(root.end) + sep + tail;
          absolute = root.absolute;
        }
        if (absolute && (!win || device)) break;
      }
      const normalized = components(tail,sep,absolute);
      if (win && namespace(device) && !normalized) return device;
      return device + (absolute ? sep : "") + normalized || ".";
    }
    function relative(from, to) {
      const a = resolve(pathString(from,"from")), b = resolve(pathString(to,"to"));
      if (key(a) === key(b)) return "";
      const left = a.split(sep).filter(Boolean), right = b.split(sep).filter(Boolean);
      let i = 0;
      while (i < left.length && i < right.length && key(left[i]) === key(right[i])) i++;
      if (win && !i) return b;
      return new Array(left.length - i).fill("..").concat(right.slice(i)).join(sep);
    }
    function basename(input, suffix) {
      const s = convert(pathString(input));
      if (suffix !== undefined) pathString(suffix,"suffix");
      const offset = win && hasDrive(s) ? 2 : 0;
      let end = s.length;
      while (end > offset && s[end - 1] === sep) end--;
      const base = s.slice(Math.max(offset, s.lastIndexOf(sep,end - 1) + 1), end);
      if (suffix === input) return "";
      return suffix && base.length > suffix.length && base.endsWith(suffix)
        ? base.slice(0, -suffix.length) : base;
    }
    function parse(input) {
      const s = convert(pathString(input));
      const offset = rootOf(s).end;
      const root = input.slice(0,offset);
      let end = s.length;
      while (end > offset && s[end - 1] === sep) end--;
      const slash = s.lastIndexOf(sep,end - 1);
      const base = input.slice(Math.max(offset, slash + 1),end);
      const dir = slash > offset ? input.slice(0,slash) : root;
      const ext = !win && base === ".." && slash === 0 ? "." : extension(base);
      return {root, dir, base, ext, name:base.slice(0, base.length - ext.length)};
    }
    function dirname(input) {
      const s = convert(pathString(input));
      const offset = rootOf(s).end;
      let end = s.length;
      while (end > offset && s[end - 1] === sep) end--;
      const slash = s.lastIndexOf(sep,end - 1);
      if (!win && offset && slash === 1) return "//";
      return input.slice(0, Math.max(offset,slash)) || ".";
    }
    function format(obj) {
      if (!obj || typeof obj !== "object" || Array.isArray(obj))
        throw Object.assign(new TypeError('The "pathObject" argument must be of type object. Received ' +
          received(obj)), {code:"ERR_INVALID_ARG_TYPE"});
      const dir = obj.dir || obj.root || "";
      const ext = obj.ext || "";
      const base = obj.base || (obj.name || "") + (ext && ext[0] !== "." ? "." + ext : ext);
      return dir && dir !== obj.root ? dir + sep + base : dir + base;
    }
    function toNamespacedPath(input) {
      if (!win || !input || typeof input !== "string") return input;
      const s = resolve(input);
      if (hasDrive(s) && s[2] === sep) return "\\\\?\\" + s;
      if (s.startsWith("\\\\") && s[2] !== "?" && s[2] !== ".") return "\\\\?\\UNC\\" + s.slice(2);
      return s;
    }
    return {
      sep, delimiter:win ? ";" : ":", normalize, join, resolve, relative, dirname, basename,
      isAbsolute: input => rootOf(convert(pathString(input))).absolute,
      extname: input => extension(basename(input)), parse, format, toNamespacedPath,
      _makeLong:toNamespacedPath,
    };
  }
  const posix = pathDialect(false), win32 = pathDialect(true);
  posix.posix = win32.posix = posix;
  posix.win32 = win32.win32 = win32;
  const pathMod = getOsInfo().platform === "win32" ? win32 : posix;
  const pathResolve = pathMod.resolve, pathDirname = pathMod.dirname;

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
          os.priority, getFsConstants(), host.constants("crypto")));
      }
      return legacyConstants;
    },
  });
  const osMod = {
    get constants() { return getOsConstants(); },
    get EOL() { return getOsInfo().eol; },
    platform: () => getOsInfo().platform,
    arch: () => getOsInfo().arch,
    availableParallelism: () => getOsInfo().parallelism,
    endianness: () => getOsInfo().endianness,
    homedir: () => getOsInfo().homedir,
    tmpdir: () => getOsInfo().tmpdir,
    hostname: () => getOsInfo().hostname,
    type: () => {
      const p = getOsInfo().platform;
      return p === "darwin" ? "Darwin" : p === "win32" ? "Windows_NT" : "Linux";
    },
  };
  // @ref LLP 0019.003#3-built-in-identity-and-discovery — use the same
  // host data as node:os. A packaged program can start on another host.
  if (handle._ctx.standalone && !Object.hasOwn(globalThis,"navigator")) {
    const token = Symbol("Navigator");
    const agent = "Node.js/" + handle._ctx.proc.versions.node.split(".")[0];
    function languages() {
      const env = handle._ctx.proc.env;
      const locale = (env.LC_ALL || env.LC_MESSAGES || env.LANG || "").split(/[.@]/)[0].replaceAll("_","-");
      try {
        if (locale && globalThis.Intl?.getCanonicalLocales)
          return Object.freeze(Intl.getCanonicalLocales(locale));
      } catch {}
      return Object.freeze(["en-US"]);
    }
    class Navigator {
      #languages;
      constructor(key) {
        if (key !== token)
          throw Object.assign(new TypeError("Illegal constructor"),{code:"ERR_ILLEGAL_CONSTRUCTOR"});
      }
      get language() { return (this.#languages ??= languages())[0]; }
      get languages() { return this.#languages ??= languages(); }
      get hardwareConcurrency() { void this.#languages; return getOsInfo().parallelism; }
      get userAgent() { void this.#languages; return agent; }
      get platform() {
        void this.#languages;
        const {platform, arch} = getOsInfo();
        if (platform === "darwin") return "MacIntel";
        if (platform === "win32") return "Win32";
        if (platform === "linux")
          return "Linux " + (arch === "x64" ? "x86_64" : arch === "ia32" ? "i686" : arch);
        if (platform === "freebsd" || platform === "openbsd")
          return (platform === "freebsd" ? "FreeBSD " : "OpenBSD ") +
            (arch === "x64" ? "amd64" : arch === "ia32" ? "i386" : arch);
        if (platform === "aix") return "AIX";
        if (platform === "sunos") return "SunOS " + (arch === "ia32" ? "i86pc" : arch);
        return platform[0].toUpperCase() + platform.slice(1) + " " + arch;
      }
    }
    for (const name of ["language","languages","hardwareConcurrency","userAgent","platform"])
      Object.defineProperty(Navigator.prototype,name,{enumerable:true});
    let instance;
    Object.defineProperty(globalThis,"Navigator",{value:Navigator,writable:true,configurable:true});
    Object.defineProperty(globalThis,"navigator",{
      get() { return instance ??= new Navigator(token); }, configurable:true, enumerable:true,
    });
  }
  if (host.osQuery) {
    // @ref LLP 0019.003#3-built-in-identity-and-discovery — read live system
    // state only when requested, including after restoring a packaged VM.
    const query = host.osQuery;
    osMod.devNull = "/dev/null";
    for (const key of ["hostname","type","machine","version","release","totalmem","freemem","uptime","loadavg"]) {
      osMod[key] = () => query(key);
    }
    osMod.tmpdir = () => {
      const env = handle._ctx.proc.env;
      const dir = env.TMPDIR || env.TMP || env.TEMP || "/tmp";
      return dir.length > 1 && dir.endsWith("/") ? dir.slice(0,-1) : dir;
    };
    osMod.homedir = () => handle._ctx.proc.env.HOME ?? osMod.userInfo().homedir;
    osMod.userInfo = (options) => {
      const enc = options?.encoding ?? "utf8";
      const [uid,gid,name,home,shell] = query("userInfo");
      const decode = bytes => enc === "buffer" ? Buffer.from(bytes) :
        Buffer.from(bytes).toString(Buffer.isEncoding(enc) ? enc : "utf8");
      return Object.assign(Object.create(null), {
        uid, gid, username:decode(name), homedir:decode(home), shell:decode(shell),
      });
    };
    function integer(name, n, min, max) {
      if (typeof n !== "number") throw Object.assign(new TypeError(
        'The "' + name + '" argument must be of type number. Received ' + received(n)),
        {code:"ERR_INVALID_ARG_TYPE"});
      if (!Number.isInteger(n) || n < min || n > max) {
        const range = Number.isInteger(n) ? ">= " + min + " && <= " + max : "an integer";
        throw Object.assign(new RangeError('The value of "' + name + '" is out of range. It must be ' +
          range + ". Received " + n), {code:"ERR_OUT_OF_RANGE"});
      }
    }
    function priority(op, pid, value) {
      integer("pid",pid,-2147483648,2147483647);
      if (op === "setPriority") integer("priority",value,-20,19);
      const result = query(op,pid,value);
      if (typeof result === "number") return result;
      const [errno,code,message] = result, syscall = "uv_os_" + op.toLowerCase();
      const err = new Error("A system error occurred: " + syscall + " returned " + code + " (" + message + ")");
      err.name = "SystemError";
      throw Object.assign(err,{code:"ERR_SYSTEM_ERROR", info:{errno,code,message,syscall}, errno,syscall});
    }
    osMod.getPriority = pid => priority("getPriority",pid === undefined ? 0 : pid);
    osMod.setPriority = (pid,n) => {
      if (n === undefined) priority("setPriority",0,pid);
      else priority("setPriority",pid,n);
    };
    osMod.cpus = () => {
      const rows = query("cpus"), result = [];
      for (let i = 0; i < rows.length; i += 7) {
        result.push({model:rows[i], speed:rows[i+1], times:{
          user:rows[i+2], nice:rows[i+3], sys:rows[i+4], idle:rows[i+5], irq:rows[i+6],
        }});
      }
      return result;
    };
    osMod.networkInterfaces = () => {
      const rows = query("networkInterfaces"), result = {};
      for (let i = 0; i < rows.length; i += 7) {
        const name = rows[i], scope = rows[i+6];
        const info = {
          address:rows[i+1], netmask:rows[i+2], family:scope < 0 ? "IPv4" : "IPv6",
          mac:rows[i+3], internal:rows[i+4], cidr:rows[i+5],
        };
        if (scope >= 0) info.scopeid = scope;
        if (!Object.hasOwn(result, name)) {
          Object.defineProperty(result, name, {value:[], enumerable:true, writable:true, configurable:true});
        }
        result[name].push(info);
      }
      return result;
    };
    for (const key of ["arch","platform","availableParallelism","endianness","homedir","tmpdir",
      "hostname","type","machine","version","release","totalmem","freemem","uptime"]) {
      const value = osMod[key];
      value[Symbol.toPrimitive] = () => value();
    }
  } else {
    osMod.cpus = () => [{model:"cpu", speed:0, times:{user:0, nice:0, sys:0, idle:0, irq:0}}];
  }

  // --- node:fs ---
  function parseEncodingOpt(opts) {
    if (typeof opts === "string") return opts;
    if (opts && typeof opts === "object" && opts.encoding) return opts.encoding;
    return null;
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

  function fileMode(mode) {
    if (typeof mode === "string") {
      if (!/^[0-7]+$/.test(mode)) throw fsError("ERR_INVALID_ARG_VALUE",
        "The argument 'mode' must be a 32-bit unsigned integer or an octal string. Received " +
        modules["node:util"].inspect(mode));
      mode = parseInt(mode,8);
    }
    return checkInt(mode ?? undefined,"mode",0xffffffff) + 0;
  }
  function fileFlags(flags) {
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
        if (typeof f !== "number") throw fsError("ERR_INVALID_ARG_VALUE",
          "The argument 'flags' is invalid. Received " + modules["node:util"].inspect(f));
        bits = checkInt(f,"flags",0x7fffffff,-0x80000000);
    }
    return bits;
  }
  const {proc} = handle._ctx;
  function errorString() { return this.name + " [" + this.code + "]: " + this.message; }
  function fsError(code, message, Type = TypeError) {
    const err = Object.assign(new Type(message), {code});
    return Object.defineProperty(err, "toString", {value:errorString, configurable:true, writable:true});
  }
  const invalidType = (key, type) => fsError("ERR_INVALID_ARG_TYPE", 'The "' + key + '" argument must be ' + type);
  function checkCallback(cb) {
    if (typeof cb !== "function") throw handle._ctx.argumentTypeError("cb","function",cb);
    return cb;
  }
  function checkedEncoding(opts, bufferAllowed = false) {
    const enc = parseEncodingOpt(opts);
    if (enc && !Buffer.isEncoding(enc) && !(enc === "buffer" && bufferAllowed))
      throw fsError("ERR_INVALID_ARG_VALUE","The argument 'encoding' is invalid encoding. Received " +
        modules["node:util"].inspect(enc));
    return enc;
  }
  function toPathStr(p, key = "path") {
    if (typeof p !== "string") {
      if (p instanceof URL) p = handle._ctx.fileURLToPath(p);
      else if (p instanceof Uint8Array) p = Buffer.from(p).toString();
      else throw handle._ctx.argumentTypeError(key, "string or an instance of Buffer or URL", p);
    }
    if (p.includes("\0")) throw fsError("ERR_INVALID_ARG_VALUE", "Path must not contain null bytes");
    return handle._ctx.expandDrivePath ? handle._ctx.expandDrivePath(p) : p;
  }
  function checkInt(n, key, max = 0x7fffffff, min = 0) {
    if (typeof n !== "number") throw handle._ctx.argumentTypeError(key, "number", n);
    if (!Number.isInteger(n) || n < min || n > max) {
      const range = !Number.isInteger(n) ? "an integer" : key === "length" ?
        (n < min ? ">= " + min : "<= " + max) : ">= " + min + " && <= " + max;
      const shown = Math.abs(n) > 0x100000000 && Number.isInteger(n)
        ? modules["node:util"].inspect(n,{numericSeparator:true}) : n;
      throw fsError("ERR_OUT_OF_RANGE", 'The value of "' + key + '" is out of range. It must be ' +
        range + '. Received ' + shown, RangeError);
    }
    return n;
  }
  function fdValue(fd) { return checkInt(fd, "fd"); }
  function fileTarget(f) { return typeof f === "number" ? fdValue(f) : toPathStr(f); }
  function filePosition(n) {
    return n == null || n === -1 ? undefined : checkInt(n, "position", Number.MAX_SAFE_INTEGER);
  }
  function readPosition(n, length) {
    if (n == null || n === -1 || n === -1n) return undefined;
    if (typeof n !== "bigint") return checkInt(n, "position", Number.MAX_SAFE_INTEGER, -1);
    const max = 0x7fffffffffffffffn - BigInt(length);
    if (n < 0n || n > max)
      throw fsError("ERR_OUT_OF_RANGE", 'The value of "position" is out of range. It must be >= -1 && <= ' +
        max + ". Received " + n + "n", RangeError);
    return n;
  }
  function byteView(buf, offset, length) {
    if (!ArrayBuffer.isView(buf))
      throw invalidType("buffer","an instance of Buffer, TypedArray, or DataView. Received " + received(buf));
    offset ??= 0;
    checkInt(offset, "offset", buf.byteLength);
    length ??= buf.byteLength - offset;
    if (!buf.byteLength && length > 0) throw fsError("ERR_INVALID_ARG_VALUE",
      "The argument 'buffer' is empty and cannot be written. Received Uint8Array(0) []");
    checkInt(length, "length", buf.byteLength - offset);
    return new Uint8Array(buf.buffer, buf.byteOffset + offset, length);
  }

  const statKeys = ["dev","mode","nlink","uid","gid","rdev","blksize","ino","size","blocks"];
  const timeKeys = ["atime","mtime","ctime","birthtime"];
  class StatsBase {
    isFile() { return (Number(this.mode) & 0o170000) === 0o100000; }
    isDirectory() { return (Number(this.mode) & 0o170000) === 0o040000; }
    isSymbolicLink() { return (Number(this.mode) & 0o170000) === 0o120000; }
    isBlockDevice() { return (Number(this.mode) & 0o170000) === 0o060000; }
    isCharacterDevice() { return (Number(this.mode) & 0o170000) === 0o020000; }
    isFIFO() { return (Number(this.mode) & 0o170000) === 0o010000; }
    isSocket() { return (Number(this.mode) & 0o170000) === 0o140000; }
  }
  // Polling and directory scans usually only inspect numeric fields. Cache
  // each Date on first access, preserving assignments before or after a read.
  for (const key of timeKeys) {
    Object.defineProperty(StatsBase.prototype,key,{
      configurable:true, enumerable:true,
      get() {
        const date = new Date(Math.round(Number(this[key+"Ms"])));
        this[key] = date;
        return date;
      },
      set(value) { Object.defineProperty(this,key,{value,configurable:true,writable:true,enumerable:true}); },
    });
  }
  let warnedStats = false;
  function Stats(...fields) {
    if (!warnedStats) {
      warnedStats = true;
      proc.emitWarning("fs.Stats constructor is deprecated.", "DeprecationWarning", "DEP0180");
    }
    const result = Object.create(Stats.prototype);
    let i = 0;
    for (const key of statKeys) result[key] = fields[i++];
    for (const key of timeKeys) result[key+"Ms"] = fields[i++];
    return result;
  }
  Object.setPrototypeOf(Stats.prototype, StatsBase.prototype);
  class BigIntStats extends StatsBase {}
  function makeStats(raw, big) {
    if (!big && Object.getPrototypeOf(raw) === Stats.prototype) return raw;
    const result = Object.create(big ? BigIntStats.prototype : Stats.prototype);
    for (const key of statKeys) result[key] = big ? BigInt(raw[key] ?? 0) : raw[key] ?? 0;
    for (const key of timeKeys)
      result[key+"Ms"] = big ? (raw[key+"Ns"] ?? 0n) / 1000000n : raw[key+"Ms"] ?? 0;
    if (big) for (const key of timeKeys) result[key+"Ns"] = raw[key+"Ns"] ?? 0n;
    return result;
  }
  function abortError(signal) {
    return Object.assign(new Error("The operation was aborted"),
      {name:"AbortError", code:"ABORT_ERR", cause:signal.reason});
  }

  // @ref LLP 0019.003#41-file-io — only a numeric request ID leaves this heap.
  const pending = new Map();
  handle._ctx.fsRequests = pending;
  let sequence = 0;
  function fileError(err) {
    if (err?.syscall === "rm" && err.code === "EISDIR") {
      const {path,syscall,code} = err;
      const errno = modules["node:os"].constants.errno.EISDIR;
      const info = {path,syscall,code,errno,message:"is a directory"};
      return Object.assign(fsError("ERR_FS_EISDIR",
        "Path is a directory: rm returned EISDIR (is a directory) " + path,Error),
        {name:"SystemError",path,syscall,errno,info});
    }
    if (err?.code === "ERR_FS_FILE_TOO_LARGE") return fsError(err.code, err.message, RangeError);
    if (err?.dest !== undefined) err.message += " -> '" + err.dest + "'";
    if (err?.message) Object.defineProperty(err, "message", {enumerable:false});
    return err;
  }
  handle.onFs = (id, err, value) => {
    const complete = pending.get(id);
    pending.delete(id);
    complete(fileError(err), value);
  };
  function submit(op, args, cb, signal) {
    if (signal?.aborted) { proc.nextTick(cb, abortError(signal)); return; }
    const id = ++sequence;
    const callback = handle._ctx.turn(cb);
    const complete = handle._ctx.captureCallback?.(callback,"FSREQCALLBACK") || callback;
    // Registration can follow submission because only the VM loop delivers replies.
    host.fsAsync(op, id, ...args);
    pending.set(id, signal ? (err, val) => complete(signal.aborted ? abortError(signal) : err, val) : complete);
  }
  function run(op, args, cb, decode, signal) {
    if (!cb) {
      let value;
      try { value = host[op](...args); } catch (err) { throw fileError(err); }
      return decode ? decode(value) : value;
    }
    submit(op, args, (err, value) => {
      if (err) return cb(err);
      if (decode) {
        try { value = decode(value); } catch (e) { return cb(e); }
      }
      if (value === undefined) cb(null);
      else cb(null, value);
    }, signal);
  }
  function checkSignal(signal) {
    if (signal !== undefined && (typeof signal !== "object" || signal === null || !("aborted" in signal)))
      throw fsError("ERR_INVALID_ARG_TYPE", 'The "options.signal" property must be an instance of AbortSignal. Received ' + received(signal));
  }
  function checkFlush(flush) {
    if (flush != null && typeof flush !== "boolean")
      throw handle._ctx.argumentTypeError("options.flush", "boolean", flush);
    return !!flush;
  }
  function readFile(cb, file, opts) {
    const enc = checkedEncoding(opts);
    checkSignal(opts?.signal);
    const args = [fileTarget(file), fileFlags(opts?.flag ?? "r")];
    if (file !== 0 && enc && normEnc(enc) === "utf8")
      return run("fsReadFileUtf8", args, cb, null, opts?.signal);
    return run("fsReadFile", args, cb, raw => {
      // @ref LLP 0019.003#41-file-io — the host hands off a fresh, exact
      // Uint8Array. Keep its view and storage together as the result.
      const buf = setPrototypeOf(raw,fileBufferPrototype);
      return enc ? buf.toString(enc) : buf;
    }, opts?.signal);
  }
  function writeFile(append, cb, file, data, opts) {
    const enc = checkedEncoding(opts);
    checkSignal(opts?.signal);
    const flush = checkFlush(opts?.flush);
    if (typeof data !== "string" && !ArrayBuffer.isView(data))
      throw invalidType("data", "a string or an instance of Buffer, TypedArray, or DataView");
    const bytes = typeof data !== "string" ? byteView(data)
      : !enc || normEnc(enc) === "utf8" ? data : Buffer.from(data, enc);
    const flags = fileFlags(opts?.flag ?? (append ? "a" : "w"));
    const mode = fileMode(opts?.mode ?? 0o666);
    const target = fileTarget(file);
    const op = append ? "fsAppendFile" : "fsWriteFile";
    if (!flush) return run(op, [target, bytes, flags, mode], cb, null, opts?.signal);
    // @ref LLP 0019.003#41-file-io — flush the descriptor we wrote even if
    // the path was renamed. Only close descriptors opened by this call.
    const owned = typeof target === "string";
    if (!cb) {
      const fd = owned ? fsMod.openSync(target, flags, mode) : target;
      try {
        run(op, [fd, bytes]);
        fsMod.fsyncSync(fd);
      } finally {
        if (owned) fsMod.closeSync(fd);
      }
      return;
    }
    const signal = opts?.signal;
    if (signal?.aborted) return proc.nextTick(cb, abortError(signal));
    function writeAndFlush(fd) {
      function finish(err) {
        if (owned) fsMod.close(fd, closeErr => cb(err || closeErr));
        else cb(err);
      }
      run(op, [fd, bytes], err => err ? finish(err) : fsMod.fsync(fd, finish), null, signal);
    }
    if (owned) fsMod.open(target, flags, mode, (err, fd) => err ? cb(err) : writeAndFlush(fd));
    else writeAndFlush(target);
  }
  function stat(link, cb, path, opts) {
    const optional = opts?.throwIfNoEntry === false;
    const missing = e => e?.code === "ENOENT" || (!link && e?.code === "ENOTDIR");
    const complete = optional && cb && !link
      ? (e, value) => missing(e) ? cb(null,undefined) : cb(e,value)
      : cb;
    try {
      const big = !!opts?.bigint;
      const name = toPathStr(path);
      if (complete) return run("fsStat",[name,link,big],complete,raw => makeStats(raw,big));
      // @ref LLP 0019.003#41-file-io — synchronous metadata needs neither
      // an argument array nor a completion closure. Keep the host's path checks.
      let raw;
      try { raw = host.fsStat(name,link,big,big ? undefined : Stats.prototype); }
      catch (err) { throw fileError(err); }
      return makeStats(raw,big);
    } catch (e) {
      if (cb || !optional || !missing(e)) throw e;
    }
  }
  function pathEncoding(opts) {
    const enc = checkedEncoding(opts, true);
    if (!enc || enc === "utf8") return undefined;
    return value => enc === "buffer" ? Buffer.from(value) : Buffer.from(value).toString(enc);
  }
  function readdir(cb, path, opts) {
    const types = !!opts?.withFileTypes;
    const convert = pathEncoding(opts);
    const args = [toPathStr(path), types, !!opts?.recursive];
    if (!cb && types) args.push(Dirent.prototype);
    // The sync host has already installed Dirent.prototype on every entry.
    if (!convert && (!types || !cb)) return run("fsReaddir",args,cb);
    return run("fsReaddir", args, cb, entries => {
      if (!types) return entries.map(convert);
      for (const entry of entries) {
        if (cb) Object.setPrototypeOf(entry, Dirent.prototype);
        if (convert) entry.name = convert(entry.name);
      }
      return entries;
    });
  }
  function mkdir(cb, path, options) {
    const mode = options && typeof options === "object" ? options.mode : options;
    if (options?.recursive !== undefined && typeof options.recursive !== "boolean")
      throw handle._ctx.argumentTypeError("options.recursive", "boolean", options.recursive);
    return run("fsMkdir", [toPathStr(path), !!options?.recursive, fileMode(mode ?? 0o777)], cb);
  }
  const maxTransfer = 64 * 1024 * 1024;
  function read(cb, fd, buf, offset, length, pos) {
    if (!ArrayBuffer.isView(buf) && cb && arguments.length <= 3) {
      offset = buf;
      const target = offset?.buffer;
      buf = target === undefined ? Buffer.alloc(16384) : target;
    }
    if (cb && arguments.length === 4 && offset === undefined)
      throw handle._ctx.argumentTypeError("options", "object", offset);
    if (offset != null && arguments.length <= 4) {
      if (typeof offset !== "object" || Array.isArray(offset))
        throw handle._ctx.argumentTypeError("options", "object", offset);
      pos = offset.position;
      length = offset.length;
      offset = offset.offset;
    }
    const view = byteView(buf, offset, length);
    const args = [fdValue(fd), Math.min(view.byteLength, maxTransfer), readPosition(pos, view.byteLength)];
    if (!view.byteLength) return cb ? proc.nextTick(cb, null, 0, buf) : 0;
    if (!cb) args.push(view);
    return run("fsReadFd", args, cb && ((err,n) => cb(err, n ?? 0, buf)), raw => {
      if (typeof raw === "number") return raw;
      if (raw.byteLength) view.set(raw);
      return raw.byteLength;
    });
  }
  function write(cb, fd, data, offset, length, pos) {
    let bytes;
    if (typeof data === "string") {
      const encoding = checkedEncoding(length) || "utf8";
      if (normEnc(encoding) === "hex" && (data.length & 1))
        throw fsError("ERR_INVALID_ARG_VALUE","The argument 'encoding' is invalid for data of length " +
          data.length + ". Received " + modules["node:util"].inspect(encoding));
      bytes = Buffer.from(data,encoding);
      pos = typeof offset === "number" ? offset : undefined;
    } else {
      if (offset && typeof offset === "object") {
        length = offset.length;
        pos = offset.position;
        offset = offset.offset;
      }
      bytes = byteView(data, offset, length);
    }
    return run("fsWriteFd", [fdValue(fd),bytes,filePosition(pos)], cb && ((err,n) => cb(err, n ?? 0, data)));
  }


  // @ref LLP 0019.003#41-file-io — one request, one cursor update. Snapshot view
  // ranges now, even if the caller changes the array before the reply arrives.
  function vector(writing, cb, fd, buffers, position) {
    fdValue(fd);
    const views = [];
    let size = 0;
    if (!Array.isArray(buffers)) throw invalidType("buffers","an ArrayBufferView[]. Received " + received(buffers));
    for (let i = 0; i < buffers.length; i++) {
      const buf = buffers[i];
      if (!ArrayBuffer.isView(buf)) throw invalidType("buffers","an ArrayBufferView[]. Received " + received(buffers));
      const len = Math.min(maxTransfer - size, buf.byteLength);
      if (len) views.push(new Uint8Array(buf.buffer, buf.byteOffset, len));
      size += len;
    }
    const pos = typeof position === "number" && position >= 0 ? position : undefined;
    const done = cb && ((err, n) => cb(err, n ?? 0, buffers));
    if (writing) {
      if (!buffers.length) return cb ? proc.nextTick(done, null, 0) : 0;
      const bytes = views.length === 1 ? views[0] : Buffer.concat(views, size);
      return run("fsWriteFd", [fd, bytes, pos], done);
    }
    return run("fsReadFd", [fd, size, pos, buffers.length === 0], done, raw => {
      let offset = 0;
      for (const view of views) {
        if (offset >= raw.byteLength) break;
        view.set(raw.subarray(offset, offset + view.byteLength));
        offset += view.byteLength;
      }
      return raw.byteLength;
    });
  }

  const fsPromises = { get constants() { return getFsConstants(); } };
  let warnedExists = false;
  const fsMod = {
    get constants() { return getFsConstants(); },
    promises:fsPromises, Stats, Dirent,
    existsSync(path) {
      try { return host.fsExists(toPathStr(path)); }
      catch (error) {
        if (!warnedExists && error.code === "ERR_INVALID_ARG_TYPE") {
          warnedExists = true;
          proc.emitWarning("Passing invalid argument types to fs.existsSync is deprecated","DeprecationWarning","DEP0187");
        }
        return false;
      }
    },
    exists(path, cb) {
      checkCallback(cb);
      try { submit("fsExists",[toPathStr(path)],(err, ok) => cb(!err && ok)); }
      catch { proc.nextTick(cb, false); }
    },
  };
  const request = (fn, args) => new Promise((resolve,reject) => {
    fn(...args, (err, value) => err ? reject(err) : resolve(value));
  });
  function method(name, impl, promise = true) {
    fsMod[name+"Sync"] = (...args) => impl(null, ...args);
    const fn = fsMod[name] = (...args) => {
      if (transfers.has(name)) fdValue(args[0]);
      const cb = name === "close" && args.length === 1 ? () => {} : checkCallback(args.pop());
      impl(cb, ...args);
    };
    if (promise) fsPromises[name] = (...args) => request(fn, args);
  }
  method("readFile", readFile);
  method("writeFile", (cb, ...args) => writeFile(false, cb, ...args));
  method("appendFile", (cb, ...args) => writeFile(true, cb, ...args));
  method("stat", (cb, path, opts) => stat(false, cb, path, opts));
  class StatFs {}
  method("statfs", (cb, path, opts) => {
    return run("fsStatfs", [toPathStr(path), !!opts?.bigint], cb,
      stats => Object.setPrototypeOf(stats, StatFs.prototype));
  });
  method("lstat", (cb, path, opts) => stat(true, cb, path, opts));
  method("readdir", readdir);
  method("mkdir", mkdir);
  let warnedTemplate = false;
  function temporaryPrefix(prefix) {
    const name = toPathStr(prefix, "prefix");
    if (!warnedTemplate && name.endsWith("X")) {
      warnedTemplate = true;
      proc.emitWarning("mkdtemp() templates ending with X are not portable. For details see: https://nodejs.org/api/fs.html");
    }
    return name;
  }
  method("mkdtemp", (cb, prefix, opts) => run("fsMkdtemp",[temporaryPrefix(prefix)],cb,pathEncoding(opts)));
  // @ref LLP 0019.003#41-file-io — keep cleanup independent of chdir,
  // display encoding and later assignments to the public path property.
  function disposableTemp(prefix, opts, cb) {
    const name = temporaryPrefix(prefix), convert = pathEncoding(opts);
    const base = pathMod.isAbsolute(name) ? "" : proc.cwd() + pathMod.sep;
    return run("fsMkdtemp",[base + name],cb, absolute => {
      const relative = absolute.slice(base.length);
      const path = convert ? convert(relative) : relative;
      const options = {recursive:true, force:true};
      const remove = cb ? () => fsPromises.rm(absolute,options) : () => fsMod.rmSync(absolute,options);
      return {path, remove, [cb ? Symbol.asyncDispose : Symbol.dispose]:remove};
    });
  }
  fsMod.mkdtempDisposableSync = (prefix, opts) => disposableTemp(prefix, opts, null);
  fsPromises.mkdtempDisposable = (prefix, opts) =>
    new Promise((resolve, reject) => disposableTemp(prefix, opts, (e, v) => e ? reject(e) : resolve(v)));
  // @ref LLP 0019.003#41-file-io — only an explicit boolean can
  // authorize a recursive removal. Check options before submitting I/O.
  function removalOptions(opts) {
    if (!opts || typeof opts !== "object" || Array.isArray(opts))
      throw handle._ctx.argumentTypeError("options","object",opts);
  }
  method("rm", (cb, path, opts = {}) => {
    path = toPathStr(path);
    removalOptions(opts);
    const flags = {__proto__:null,...opts};
    for (const key of ["force","recursive"]) {
      if (Object.hasOwn(flags,key) && typeof flags[key] !== "boolean")
        throw handle._ctx.argumentTypeError("options."+key,"boolean",flags[key]);
    }
    if (Object.hasOwn(flags,"maxRetries")) checkInt(flags.maxRetries,"options.maxRetries",0xffffffff);
    if (Object.hasOwn(flags,"retryDelay")) checkInt(flags.retryDelay,"options.retryDelay");
    return run("fsRm",[path,flags.recursive === true,flags.force === true],cb);
  });
  method("rmdir", (cb, path, opts = {}) => {
    path = toPathStr(path);
    removalOptions(opts);
    const value = opts.recursive;
    if (value !== undefined) throw fsError("ERR_INVALID_ARG_VALUE",
      "The property 'options.recursive' is no longer supported. Received " + modules["node:util"].inspect(value));
    return run("fsRmdir",[path],cb);
  });
  method("unlink", (cb, path) => run("fsUnlink",[toPathStr(path)],cb));
  method("realpath", (cb, path, opts) => run("fsRealpath",[toPathStr(path)],cb,pathEncoding(opts)));
  fsMod.realpathSync.native = fsMod.realpathSync;
  fsMod.realpath.native = fsMod.realpath;
  method("rename", (cb, from, to) => run("fsRename",[toPathStr(from,"oldPath"),toPathStr(to,"newPath")],cb));
  method("copyFile", (cb, from, to, flags) =>
    run("fsCopyFile",[toPathStr(from,"src"),toPathStr(to,"dest"),checkInt(flags??0,"mode",7)],cb));
  method("access", (cb, path, mode) => run("fsAccess",[toPathStr(path),checkInt(mode??0,"mode",7)],cb));
  // @ref LLP 0019.003#41-file-io — validate the mode before submitting
  // the operation. A descriptor operation never follows a renamed path.
  fsMod.chmodSync = (path,mode) => run("fsChmod",[toPathStr(path),fileMode(mode)]);
  fsMod.chmod = (path,mode,cb) => run("fsChmod",[toPathStr(path),fileMode(mode)],checkCallback(cb));
  fsPromises.chmod = (path,mode) => request(fsMod.chmod,[path,mode]);
  fsMod.fchmodSync = (fd,mode) => {
    const bits = fileMode(mode);
    return run("fsFchmod",[fdValue(fd),bits]);
  };
  fsMod.fchmod = (fd,mode,cb) => {
    const bits = fileMode(mode);
    checkCallback(cb);
    run("fsFchmod",[fdValue(fd),bits],cb);
  };

  // A temporary descriptor belongs to the path operation, including on
  // validation failure after open. Never close the caller's own descriptor.
  function withFdSync(path,flags,fn,arg) {
    const fd = fsMod.openSync(path,flags);
    try { return fn(fd,arg); }
    finally { fsMod.closeSync(fd); }
  }
  function withFd(path,flags,op,arg,cb) {
    fsMod.open(path,flags,(err,fd) => {
      if (err) return cb(err);
      const finish = err => fsMod.close(fd,closeErr => cb(err || closeErr));
      try { run(op,[fd,arg],finish); }
      catch (error) { finish(error); }
    });
  }
  async function withHandle(path,flags,method,arg) {
    const handle = await fsPromises.open(path,flags);
    try { await handle[method](arg); }
    finally { await handle.close(); }
  }
  if (getOsInfo().platform === "darwin") {
    const linkFlags = () => getFsConstants().O_WRONLY | getFsConstants().O_SYMLINK;
    fsMod.lchmodSync = (path,mode) => withFdSync(path,linkFlags(),fsMod.fchmodSync,mode);
    fsMod.lchmod = (path,mode,cb) => {
      checkCallback(cb);
      withFd(path,linkFlags(),"fsFchmod",fileMode(mode),cb);
    };
    fsPromises.lchmod = (path,mode) => withHandle(path,linkFlags(),"chmod",mode);
  } else {
    fsMod.lchmod = fsMod.lchmodSync = undefined;
    fsPromises.lchmod = async () => {
      throw fsError("ERR_METHOD_NOT_IMPLEMENTED","The lchmod() method is not implemented",Error);
    };
  }
  // @ref LLP 0019.003#41-file-io — validate ownership before the callback.
  for (const [name,op] of [["chown","fsChown"],["lchown","fsLchown"],["fchown","fsFchown"]]) {
    const target = name === "fchown" ? fdValue : toPathStr;
    const args = (file,uid,gid) => [target(file),checkInt(uid,"uid",0xffffffff,-1),checkInt(gid,"gid",0xffffffff,-1)];
    fsMod[name+"Sync"] = (file,uid,gid) => run(op,args(file,uid,gid));
    const fn = fsMod[name] = (file,uid,gid,cb) => run(op,args(file,uid,gid),checkCallback(cb));
    if (name !== "fchown") fsPromises[name] = (file,uid,gid) => request(fn,[file,uid,gid]);
  }
  // @ref LLP 0019.003#41-file-io — only negative numeric times request now.
  function timestamp(value) {
    if (value instanceof Date) return value.getTime() / 1000;
    if (typeof value === "string" && !Number.isNaN(Number(value))) return Number(value);
    if (typeof value === "number" && Number.isFinite(value)) return value < 0 ? dateNow() / 1000 : value;
    throw invalidType("time","an instance of Date or an Time in seconds");
  }
  fsMod._toUnixTimestamp = timestamp;
  for (const [name,op] of [["utimes","fsUtimes"],["lutimes","fsLutimes"],["futimes","fsFutimes"]]) {
    const target = name === "futimes" ? fdValue : toPathStr;
    const args = (file,a,m) => [target(file),timestamp(a),timestamp(m)];
    fsMod[name+"Sync"] = (file,a,m) => run(op,args(file,a,m));
    const fn = fsMod[name] = (file,a,m,cb) => run(op,args(file,a,m),checkCallback(cb));
    if (name !== "futimes") fsPromises[name] = (file,a,m) => request(fn,[file,a,m]);
  }
  method("link", (cb, from, to) => run("fsLink",[toPathStr(from),toPathStr(to)],cb));
  method("symlink", (cb, from, to, type) => {
    const args = [toPathStr(from,"target"),toPathStr(to)];
    if (type != null && !["dir","file","junction"].includes(type))
      throw fsError("ERR_INVALID_ARG_VALUE",
        "The argument 'type' must be one of: 'dir', 'file', 'junction', null, undefined. Received " +
        modules["node:util"].inspect(type));
    return run("fsSymlink",[...args,type],cb);
  });
  method("readlink", (cb, path, opts) => run("fsReadlink",[toPathStr(path)],cb,pathEncoding(opts)));
  function truncateLength(len = 0) {
    return Math.max(0,checkInt(len,"len",Number.MAX_SAFE_INTEGER,Number.MIN_SAFE_INTEGER));
  }
  fsMod.ftruncateSync = (fd,len) => {
    const size = truncateLength(len);
    return run("fsFtruncate",[fdValue(fd),size]);
  };
  fsMod.ftruncate = (fd,len,cb) => {
    if (typeof len === "function") { cb = len; len = 0; }
    const size = truncateLength(len);
    checkCallback(cb);
    run("fsFtruncate",[fdValue(fd),size],cb);
  };
  fsMod.truncateSync = (path,len) => withFdSync(path,"r+",fsMod.ftruncateSync,len);
  fsMod.truncate = (path,len,cb) => {
    if (typeof len === "function") { cb = len; len = 0; }
    withFd(path,"r+","fsFtruncate",truncateLength(len),checkCallback(cb));
  };
  fsPromises.truncate = (path,len) => withHandle(path,"r+","truncate",len);
  method("open", (cb, path, flags, mode) => run("fsOpen",[toPathStr(path),fileFlags(flags),fileMode(mode??0o666)],cb), false);
  method("read", read, false);
  method("write", write, false);
  method("readv", (cb, ...args) => vector(false, cb, ...args), false);
  method("writev", (cb, ...args) => vector(true, cb, ...args), false);
  method("close", (cb, fd) => run("fsCloseFd",[fdValue(fd)],cb), false);
  method("fstat", (cb, fd, opts) => {
    const big = !!opts?.bigint;
    const proto = cb || big ? undefined : Stats.prototype;
    return run("fsFstat",[fdValue(fd),big,undefined,proto],cb, raw => makeStats(raw,big));
  }, false);
  method("fsync", (cb, fd) => run("fsFsync",[fdValue(fd)],cb), false);
  method("fdatasync", (cb, fd) => run("fsFdatasync",[fdValue(fd)],cb), false);
  if (host.fsWatch) {
    // @ref LLP 0019.003#41-file-io — native subscriptions share an OS monitor.
    // A close can race a queued event, so check the ID again on delivery.
    const watchers = new Map();
    handle.onFsWatch = (id, rename, value) => watchers.get(id)?.(rename, value);
    function watchOptions(options) {
      if (options == null) return {};
      if (typeof options === "string") return {encoding:options};
      if (typeof options !== "object" || Array.isArray(options))
        throw invalidType("options", "a string or object");
      for (const key of ["persistent","recursive"])
        if (options[key] !== undefined && typeof options[key] !== "boolean")
          throw invalidType("options." + key, "a boolean");
      if (options.signal !== undefined && !(options.signal instanceof AbortSignal))
        throw invalidType("options.signal", "an AbortSignal");
      return options;
    }
    function ignoreTests(ignore) {
      if (ignore == null) return [];
      return (Array.isArray(ignore) ? ignore : [ignore]).map(test => {
        if (typeof test === "function") return test;
        if (test instanceof RegExp) return name => test.test(name);
        if (typeof test !== "string") throw invalidType("options.ignore", "a glob, RegExp or function");
        if (!test) throw fsError("ERR_INVALID_ARG_VALUE","Expected a non-empty glob");
        return name => pathMod.matchesGlob(pathMod.basename(name),test) || pathMod.matchesGlob(name,test);
      });
    }
    class FSWatcher extends EventEmitter {
      ref() { if (this._id) host.fsWatch(this._id,1); return this; }
      unref() { if (this._id) host.fsWatch(this._id,2); return this; }
      close() {
        const id = this._id;
        if (!id) return;
        this._id = 0;
        host.fsWatch(id,3);
        this._abort?.[Symbol.dispose]();
        const callback = watchers.get(id);
        watchers.delete(id);
        proc.nextTick(() => { callback.destroy?.(); this.emit("close"); });
      }
    }
    fsMod.watch = function watch(filename, options, listener) {
      const path = toPathStr(filename);
      if (typeof options === "function") { listener = options; options = undefined; }
      const opts = watchOptions(options);
      const convert = pathEncoding(opts);
      const tests = ignoreTests(opts.ignore);
      const watcher = new FSWatcher();
      if (listener !== undefined) watcher.on("change", checkCallback(listener));
      function dispatch(rename, value) {
        if (rename === undefined) {
          watcher.close();
          watcher.emit("error",fileError(value));
        } else if (!tests.some(test => test(value))) {
          watcher.emit("change",rename ? "rename" : "change",convert ? convert(value) : value);
        }
      }
      const id = ++sequence;
      try { host.fsWatch(id,0,path,!!opts.recursive); }
      catch (e) { e.filename = path; throw fileError(e); }
      watcher._id = id;
      watchers.set(id,handle._ctx.captureCallback(handle._ctx.turn(dispatch),"FSEVENTWRAP",true));
      if (opts.persistent === false) watcher.unref();
      if (opts.signal) watcher._abort = EventEmitter.addAbortListener(opts.signal, () => watcher.close());
      return watcher;
    };
    fsPromises.watch = async function* watch(filename, options) {
      const opts = watchOptions(options);
      const max = checkInt(opts.maxQueue ?? 2048, "options.maxQueue");
      const overflow = opts.overflow ?? "ignore";
      if (overflow !== "ignore" && overflow !== "error")
        throw fsError("ERR_INVALID_ARG_VALUE","Invalid overflow behavior");
      if (opts.signal?.aborted) throw abortError(opts.signal);
      const queue = [];
      let wake, error, done = false;
      const watcher = fsMod.watch(filename,opts,(eventType,name) => {
        if (queue.length < max) queue.push({eventType, filename:name});
        else if (overflow === "error") {
          error = fsError("ERR_FS_WATCH_QUEUE_OVERFLOW","File watch queue overflow",Error);
          watcher.close();
        } else proc.emitWarning("File watch queue overflow");
        wake?.();
      });
      watcher.on("error",err => { error = err; wake?.(); });
      watcher.on("close",() => { done = true; wake?.(); });
      try {
        while (true) {
          if (opts.signal?.aborted) throw abortError(opts.signal);
          if (error) throw error;
          if (queue.length) yield queue.shift();
          else if (done) return;
          else {
            await new Promise(resolve => { wake = resolve; });
            wake = undefined;
          }
        }
      } finally { watcher.close(); }
    };

    // watchFile compares stat results even when a name has no inode to watch.
    // Share one poll and never overlap requests for the same filename.
    const polling = new Map();
    class StatWatcher extends EventEmitter {
      constructor(path, opts) {
        super();
        this._path = path;
        this._ref = opts.persistent !== false;
        this._interval = checkInt(opts.interval ?? 5007, "interval");
        this._bigint = !!opts.bigint;
        this._poll();
      }
      ref() { this._ref = true; this._timer?.ref(); return this; }
      unref() { this._ref = false; this._timer?.unref(); return this; }
      stop() {
        if (polling.get(this._path) !== this) return;
        polling.delete(this._path);
        clearTimeout(this._timer);
        proc.nextTick(() => this.emit("stop"));
      }
      _poll() {
        fsMod.stat(this._path, {bigint:this._bigint}, (err, current) => {
          if (polling.get(this._path) !== this) return;
          const previous = this._previous;
          const changed = previous ? !!err !== this._missing || (!err &&
            ["mtimeMs","ctimeMs","mtimeNs","ctimeNs","size","ino","mode","nlink","uid","gid"].some(k => current[k] !== previous[k])) : !!err;
          this._missing = !!err;
          const now = current || makeStats({},this._bigint);
          if (!err || !previous) this._previous = now;
          this._timer = setTimeout(() => this._poll(), this._interval);
          if (!this._ref) this._timer.unref();
          if (changed) this.emit("change", now, previous || makeStats({},this._bigint));
        });
      }
    }
    fsMod.watchFile = function watchFile(filename, options, listener) {
      const path = pathResolve(toPathStr(filename));
      if (typeof options === "function") { listener = options; options = undefined; }
      checkCallback(listener);
      let watcher = polling.get(path);
      if (!watcher) {
        watcher = new StatWatcher(path,options ?? {});
        polling.set(path,watcher);
      }
      return watcher.on("change",listener);
    };
    fsMod.unwatchFile = function unwatchFile(filename, listener) {
      const watcher = polling.get(pathResolve(toPathStr(filename)));
      if (!watcher) return;
      if (typeof listener === "function") watcher.removeListener("change",listener);
      else watcher.removeAllListeners("change");
      if (!watcher.listenerCount("change")) watcher.stop();
    };
  }

  const readFileSync = fsMod.readFileSync;
  const custom = Symbol.for("nodejs.util.promisify.custom");
  function transfer(name, fromHandle, fd, args) {
    const count = name.startsWith("read") ? "bytesRead" : "bytesWritten";
    // @ref LLP 0019.003#41-file-io — promisified writev alone uses singular "buffer".
    const data = name === "readv" || (fromHandle && name === "writev") ? "buffers" : "buffer";
    return new Promise((resolve,reject) => fsMod[name](fd, ...args, (err, n, buf) => {
      if (err) return reject(err);
      const result = fromHandle ? Object.create(null) : {};
      result[count] = n;
      result[data] = buf;
      resolve(result);
    }));
  }
  const transfers = new Set(["read", "write", "readv", "writev"]);
  for (const name of transfers) {
    const promise = (fd,...args) => transfer(name, false, fd, args);
    const length = name.endsWith("v") ? 4 : 6;
    for (const fn of [fsMod[name],promise]) {
      Object.defineProperty(fn,"name",{value:name,configurable:true});
      Object.defineProperty(fn,"length",{value:length,configurable:true});
    }
    fsMod[name][custom] = promise;
  }
  fsMod.exists[custom] = function exists(path) {
    return new Promise(resolve => fsMod.exists(path, resolve));
  };

  function iterableData(value) {
    return typeof value !== "string" && !ArrayBuffer.isView(value) &&
      (typeof value?.[Symbol.iterator] === "function" || typeof value?.[Symbol.asyncIterator] === "function");
  }
  async function writeIterable(fd, chunks, opts) {
    const options = {encoding:checkedEncoding(opts),signal:opts?.signal};
    checkSignal(options.signal);
    const flush = checkFlush(opts?.flush);
    if (options.signal?.aborted) throw abortError(options.signal);
    for await (const chunk of chunks) {
      await request(fsMod.writeFile, [fd, chunk, options]);
    }
    if (flush) await request(fsMod.fsync,[fd]);
  }
  // @ref LLP 0019.003#41-file-io — the transferable owner and outstanding
  // operations must not be inferred from writable properties on the wrapper.
  const owners = new WeakMap();
  function receive(fd) { return new FileHandle(owners, fd); }
  handle._ctx.fileHandles = {
    has:file => owners.has(file),
    receive,
    transferable(file) {
      const state = owners.get(file);
      if (state.closed || state.moved)
        throw new DOMException("Cannot clone object of unsupported type.", "DataCloneError");
      if (state.active || state.closing || state.streams)
        throw new DOMException("Cannot transfer FileHandle while in use", "DataCloneError");
      return state.fd;
    },
    detach(file, discard) {
      const state = owners.get(file), fd = state.fd;
      state.moved = true;
      state.fd = -1;
      if (discard) host.fsCloseFd(fd);
    },
  };
  // @ref LLP 0019.003#41-file-io — an options object or null in the
  // first slot selects the options overload even with trailing arguments.
  function handleReadArgs(buffer,offset,length,position) {
    if (!ArrayBuffer.isView(buffer)) {
      if (buffer != null && (typeof buffer !== "object" || Array.isArray(buffer)))
        throw handle._ctx.argumentTypeError("options","object",buffer);
      const opts = buffer ?? {};
      const target = opts.buffer;
      buffer = target === undefined ? Buffer.alloc(16384) : target;
      offset = opts.offset;
      length = opts.length;
      position = opts.position;
    }
    if (offset && typeof offset === "object") {
      const opts = offset;
      offset = opts.offset;
      length = opts.length;
      position = opts.position;
    }
    return [buffer,offset,length,position];
  }
  async function handleOperation(file,name,args) {
    const state = owners.get(file);
    if (!state) throw fsError("ERR_INTERNAL_ASSERTION","handle must be an instance of FileHandle",Error);
    const fd = state.fd;
    if (fd < 0 || state.closing) {
      const message = state.moved ? "The FileHandle has been transferred" : "file closed";
      throw Object.assign(new Error(message), {code:"EBADF",syscall:name});
    }
    state.active++;
    try {
      if (name === "read") args = handleReadArgs(...args);
      if (transfers.has(name)) return await transfer(name, true, fd, args);
      if (name === "ftruncate") args[0] = truncateLength(args[0]);
      if ((name === "writeFile" || name === "appendFile") && iterableData(args[0]))
        return await writeIterable(fd,...args);
      return await request(fsMod[name],[fd,...args]);
    } finally {
      if (!--state.active) state.waiting?.();
    }
  }
  class FileHandle extends EventEmitter {
    constructor(key, fd) {
      super();
      if (key !== owners) throw new TypeError("Illegal constructor");
      owners.set(this,{__proto__:null, fd, active:0, streams:0});
    }
    get fd() { return owners.get(this).fd; }
    createReadStream(opts) { return fsMod.createReadStream(undefined, {...opts,fd:this}); }
    createWriteStream(opts) { return fsMod.createWriteStream(undefined, {...opts,fd:this}); }
    readableWebStream(options = {}) {
      if (!options || typeof options !== "object" || Array.isArray(options))
        throw handle._ctx.argumentTypeError("options","object",options);
      const {type, autoClose = false} = options;
      if (typeof autoClose !== "boolean")
        throw handle._ctx.argumentTypeError("options.autoClose","boolean",autoClose);
      if (type !== undefined && type !== "bytes")
        proc.emitWarning('A non-"bytes" options.type has no effect. A byte-oriented steam is always created.',
          "ExperimentalWarning");
      const state = owners.get(this);
      if (state.closing || state.fd < 0 || state.locked)
        throw fsError("ERR_INVALID_STATE", "Invalid state: The FileHandle is " +
          (state.locked ? "locked" : state.fd < 0 ? "closed" : "closing"), Error);
      return byteStream(this, state, autoClose);
    }
    readLines(options) {
      return modules["node:readline"].createInterface({input:this.createReadStream(options), crlfDelay:Infinity});
    }
    read(...args) { return handleOperation(this,"read",args); }
    write(...args) { return handleOperation(this,"write", args); }
    readv(...args) { return handleOperation(this,"readv", args); }
    writev(...args) { return handleOperation(this,"writev", args); }
    stat(...args) { return handleOperation(this,"fstat", args); }
    truncate(len) { return handleOperation(this,"ftruncate", [len]); }
    sync() { return handleOperation(this,"fsync", []); }
    datasync() { return handleOperation(this,"fdatasync", []); }
    chmod(mode) { return handleOperation(this,"fchmod", [mode]); }
    chown(uid,gid) { return handleOperation(this,"fchown", [uid,gid]); }
    utimes(atime,mtime) { return handleOperation(this,"futimes", [atime,mtime]); }
    readFile(...args) { return handleOperation(this,"readFile", args); }
    writeFile(...args) { return handleOperation(this,"writeFile", args); }
    appendFile(...args) { return handleOperation(this,"appendFile", args); }
    close() {
      const state = owners.get(this);
      if (state.moved) return Promise.resolve();
      if (!state.closing) {
        state.closing = release(state);
        this.emit("close");
      }
      return state.closing;
    }
  }
  async function release(state) {
    if (state.active) await new Promise(resolve => { state.waiting = resolve; });
    const fd = state.fd;
    state.fd = -1;
    try { await request(fsMod.close,[fd]); }
    finally { state.closed = true; }
  }
  // @ref LLP 0019.003#41-file-io — one pull, one read into the pending
  // request. Web core resolves pending BYOB reads on controller.close().
  function byteStream(file, state, autoClose) {
    let controller, done = false;
    function stop() {
      if (done) return;
      done = true;
      state.streams--;
      file.off("close", end);
      if (autoClose) return file.close();
    }
    function end() {
      if (done) return;
      const closing = stop();
      controller.close();
      return closing;
    }
    return new ReadableStream({
      type:"bytes", autoAllocateChunkSize:16384,
      start(c) {
        controller = c;
        state.locked = true;
        state.streams++;
        file.once("close", end);
      },
      async pull() {
        if (done) return;
        const byob = controller.byobRequest;
        try {
          const {bytesRead} = await file.read(byob.view);
          if (done) return;
          if (!bytesRead) return end();
          byob.respond(bytesRead);
        } catch (e) {
          if (done) return;
          await stop();
          throw e;
        }
      },
      cancel:stop,
    });
  }
  if (Symbol.asyncDispose) FileHandle.prototype[Symbol.asyncDispose] = FileHandle.prototype.close;
  fsPromises.open = async (...args) => receive(await request(fsMod.open, args));
  // @ref LLP 0019.003#41-file-io — capture the file version synchronously.
  // A Blob can outlive any reader. Only hold a descriptor during one pull.
  if (handle._ctx.standalone && typeof globalThis.Blob === "function") {
    const {statSync} = fsMod, {open} = fsPromises;
    fsMod.openAsBlob = function openAsBlob(path, options = {}) {
      if (!options || typeof options !== "object" || Array.isArray(options))
        throw handle._ctx.argumentTypeError("options","object",options);
      const type = options.type ?? "";
      if (typeof type !== "string") throw handle._ctx.argumentTypeError("options.type","string",type);
      const name = toPathStr(path);
      // Keep trailing separators and symlink/.. traversal for the OS.
      const absolute = name && !pathMod.isAbsolute(name) ? proc.cwd() + pathMod.sep + name : name;
      let initial;
      try { initial = statSync(absolute,{bigint:true}); }
      catch { throw fsError("ERR_INVALID_ARG_VALUE","Unable to open file as blob"); }
      const unreadable = () => new DOMException("The blob could not be read","NotReadableError");
      function check(stat) {
        if (stat.dev !== initial.dev || stat.ino !== initial.ino ||
            stat.size !== initial.size || stat.mtimeNs !== initial.mtimeNs) throw unreadable();
      }
      async function read(position,length) {
        if (!initial.isFile()) throw unreadable();
        let file;
        try {
          file = await open(absolute,"r");
          check(await file.stat({bigint:true}));
          const bytes = new Uint8Array(length);
          for (let offset = 0; offset < length;) {
            const {bytesRead} = await file.read(bytes,offset,length-offset,position+offset);
            if (!bytesRead) throw unreadable();
            offset += bytesRead;
          }
          check(await file.stat({bigint:true}));
          return bytes;
        } catch { throw unreadable(); }
        finally { if (file) await file.close(); }
      }
      return Promise.resolve(handle._ctx.webStreams.createFileBlob(Number(initial.size),type,read));
    };
  }
  for (const name of ["readFile","writeFile","appendFile"]) {
    fsPromises[name] = async (file,...args) => {
      if (file instanceof FileHandle) return file[name](...args);
      if (name !== "readFile" && iterableData(args[0])) {
        const [chunks,opts] = args;
        checkedEncoding(opts);
        checkSignal(opts?.signal);
        checkFlush(opts?.flush);
        if (opts?.signal?.aborted) throw abortError(opts.signal);
        const fh = await fsPromises.open(file, opts?.flag ?? (name === "appendFile" ? "a" : "w"), opts?.mode);
        try { await writeIterable(fh.fd, chunks, opts); }
        finally { await fh.close(); }
        return;
      }
      return request(fsMod[name], [toPathStr(file),...args]);
    };
  }

  modules["node:path"] = pathMod;
  modules["node:path/posix"] = posix;
  modules["node:path/win32"] = win32;
  modules["node:os"] = osMod;
  modules["node:fs"] = fsMod;
  modules["node:fs/promises"] = fsPromises;

  handle._ctx.pathDirname = pathDirname;
  handle._ctx.pathResolve = pathResolve;
  handle._ctx.readFileSync = readFileSync;
  return {
    validators:{received, invalidType, fsError, checkInt, toPathStr, parseEncodingOpt, abortError},
    readdir, FileHandle, owners, fdValue, fileFlags, fileMode, checkedEncoding, checkSignal, checkFlush, maxTransfer,
  };
}
