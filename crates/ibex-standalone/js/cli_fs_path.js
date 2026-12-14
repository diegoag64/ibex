// Tier 1 FS, Path, OS and URL shims (`LLP 0019`).

export function init(host, handle) {
  const { Buffer, EventEmitter, Readable, Writable, normEnc, modules, getOsInfo } = handle._ctx;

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
    function normalize(input) {
      const s = convert(pathString(input));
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
      const nonempty = [];
      for (const part of parts) if (pathString(part)) nonempty.push(part);
      if (!nonempty.length) return ".";
      let joined = nonempty.join(sep);
      // A DOS device in an argument is opaque to Windows path joining.
      if (win && nonempty.some(part => deviceName.test(part))) return convert(joined);
      if (win && !/^[\\/]{2}[^\\/]/.test(nonempty[0])) joined = joined.replace(/^[\\/]{2,}/, sep);
      return normalize(joined);
    }
    function resolve(...parts) {
      let tail = "", absolute = false, device = "";
      for (let i = parts.length - 1; i >= -1; i--) {
        const s = convert(i < 0 ? handle._ctx.proc.cwd() : pathString(parts[i]));
        if (!s) continue;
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
      matchesGlob:(input, pattern) => pathGlob(win, pathString(input), pathString(pattern,"pattern")),
    };
  }
  const posix = pathDialect(false), win32 = pathDialect(true);
  posix.posix = win32.posix = posix;
  posix.win32 = win32.win32 = win32;
  const pathMod = getOsInfo().platform === "win32" ? win32 : posix;
  const pathResolve = pathMod.resolve, pathDirname = pathMod.dirname;

  // Match components and globstars separately. One row of reachable offsets
  // avoids recursive backtracking through adjacent wildcards.
  function globRow(values, pattern, wildcard, consumes, accepts, requireTail = false) {
    const row = new Uint8Array(values.length + 1);
    row[0] = 1;
    for (let j = 0; j < pattern.length; j++) {
      const token = pattern[j];
      if (token === wildcard) {
        if (requireTail && j === pattern.length-1) row[values.length] = 0;
        for (let i = 0; i < values.length; i++) {
          if (row[i] && consumes(values[i])) row[i+1] = 1;
        }
      } else {
        for (let i = values.length; i > 0; i--) {
          row[i] = row[i-1] && accepts(values[i-1],token) ? 1 : 0;
        }
        row[0] = 0;
      }
    }
    return !!row[values.length];
  }

  function globComponent(value, pattern) {
    if (value === pattern) return true;
    if (!value || (value[0] === "." && pattern[0] !== ".")) return false;
    const tokens = [];
    for (let i = 0; i < pattern.length; i++) {
      if (pattern[i] === "[") {
        const end = pattern.indexOf("]", i+1);
        if (end > i+1) {
          const body = pattern.slice(i+1,end);
          const range = body[0] === "!" ? "^" + body.slice(1) : body;
          try {
            tokens.push(new RegExp("[" + range + "]"));
            i = end;
            continue;
          } catch (_) { /* A malformed class is literal. */ }
        }
      }
      tokens.push(pattern[i]);
    }
    return globRow(value, tokens, "*", () => true, (c,t) =>
      t === "?" || c === t || (typeof t === "object" && t.test(c)));
  }

  function pathGlob(win, input, pattern) {
    const parts = (win ? input.replaceAll("\\","/") : input).split(/\/+/);
    const globs = pattern.split(/[\\/]+/).filter((g,i,a) => g !== "**" || a[i-1] !== "**");
    const last = globs[globs.length-1];
    if (parts.length > 1 && parts[parts.length-1] === "" && last && last !== "**") parts.pop();
    // A trailing /** needs a separator, even when an earlier ** matched no directories.
    return globRow(parts, globs, "**", part => !part.startsWith("."), globComponent, globs.length > 1);
  }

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
      const e = new TypeError('File URL host must be "localhost" or empty on ' + proc.platform);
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
    if (typeof mode === "string" && /^[0-7]+$/.test(mode)) mode = parseInt(mode, 8);
    if (!Number.isInteger(mode) || mode < 0 || mode > 0xffffffff) {
      const err = new TypeError("Invalid file mode");
      err.code = "ERR_INVALID_ARG_VALUE";
      throw err;
    }
    return mode;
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
        if (!Number.isInteger(f) || f < -2147483648 || f > 2147483647) {
          const err = new TypeError("Invalid file open flags");
          err.code = "ERR_INVALID_ARG_VALUE";
          throw err;
        }
        bits = f;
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
    if (typeof cb !== "function") throw invalidType("cb", "a function");
    return cb;
  }
  function checkedEncoding(opts, bufferAllowed = false) {
    const enc = parseEncodingOpt(opts);
    if (enc && !Buffer.isEncoding(enc) && !(enc === "buffer" && bufferAllowed))
      throw fsError("ERR_INVALID_ARG_VALUE", "Invalid encoding: " + enc);
    return enc;
  }
  function toPathStr(p) {
    if (typeof p !== "string") {
      if (p instanceof URL) p = fileURLToPath(p);
      else if (p instanceof Uint8Array) p = Buffer.from(p).toString();
      else throw invalidType("path", "a string or an instance of Buffer or URL");
    }
    if (p.includes("\0")) throw fsError("ERR_INVALID_ARG_VALUE", "Path must not contain null bytes");
    return p;
  }
  function checkInt(n, key, max = 0x7fffffff, min = 0) {
    if (typeof n !== "number") throw invalidType(key, "a number");
    if (!Number.isInteger(n) || n < min || n > max) {
      const range = Number.isInteger(n) ? ">= " + min + " && <= " + max : "an integer";
      throw fsError("ERR_OUT_OF_RANGE", 'The value of "' + key + '" is out of range. It must be ' +
        range + '. Received ' + n, RangeError);
    }
    return n;
  }
  function fdValue(fd) { return checkInt(fd, "fd"); }
  function fileTarget(f) { return typeof f === "number" ? fdValue(f) : toPathStr(f); }
  function filePosition(n) {
    return n == null || n === -1 ? undefined : checkInt(n, "position", Number.MAX_SAFE_INTEGER);
  }
  function byteView(buf, offset, length) {
    if (!ArrayBuffer.isView(buf)) throw invalidType("buffer","an instance of Buffer, TypedArray, or DataView");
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
  let sequence = 0;
  function fileError(err) {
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
    const complete = handle._ctx.captureCallback?.(cb,"FSREQCALLBACK") || cb;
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
  function readFile(cb, file, opts) {
    const enc = checkedEncoding(opts);
    const args = [fileTarget(file), fileFlags(opts?.flag ?? "r")];
    if (file !== 0 && enc && normEnc(enc) === "utf8")
      return run("fsReadFileUtf8", args, cb, null, opts?.signal);
    return run("fsReadFile", args, cb, raw => {
      const buf = new Buffer(raw.buffer, raw.byteOffset, raw.byteLength);
      return enc ? buf.toString(enc) : buf;
    }, opts?.signal);
  }
  function writeFile(append, cb, file, data, opts) {
    const enc = checkedEncoding(opts);
    if (typeof data !== "string" && !ArrayBuffer.isView(data))
      throw invalidType("data", "a string or an instance of Buffer, TypedArray, or DataView");
    const bytes = typeof data !== "string" ? byteView(data)
      : !enc || normEnc(enc) === "utf8" ? data : Buffer.from(data, enc);
    const flags = fileFlags(opts?.flag ?? (append ? "a" : "w"));
    const mode = fileMode(opts?.mode ?? 0o666);
    return run(append ? "fsAppendFile" : "fsWriteFile",
      [fileTarget(file), bytes, flags, mode, !!opts?.flush], cb, null, opts?.signal);
  }
  function stat(link, cb, path, opts) {
    const optional = opts?.throwIfNoEntry === false;
    const missing = e => e?.code === "ENOENT" || (!link && e?.code === "ENOTDIR");
    const complete = optional && cb && !link
      ? (e, value) => missing(e) ? cb(null,undefined) : cb(e,value)
      : cb;
    try {
      const big = !!opts?.bigint;
      return run("fsStat", [toPathStr(path),link,big], complete, raw => makeStats(raw,big));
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
    return run("fsReaddir", args, cb, entries => {
      if (!types) return convert ? entries.map(convert) : entries;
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
      throw invalidType("options.recursive", "a boolean");
    return run("fsMkdir", [toPathStr(path), !!options?.recursive, fileMode(mode ?? 0o777)], cb);
  }
  function read(cb, fd, buf, offset, length, pos) {
    if (!ArrayBuffer.isView(buf) && cb) {
      offset = buf;
      buf = offset?.buffer ?? Buffer.alloc(16384);
    }
    if (offset && typeof offset === "object") {
      pos = offset.position;
      length = offset.length;
      offset = offset.offset;
    }
    const view = byteView(buf, offset, length);
    const args = [fdValue(fd), Math.min(view.byteLength, 64 * 1024 * 1024), filePosition(pos)];
    return run("fsReadFd", args, cb && ((err,n) => cb(err, n ?? 0, buf)), raw => {
      if (raw.byteLength) view.set(raw);
      return raw.byteLength;
    });
  }
  function write(cb, fd, data, offset, length, pos) {
    let bytes;
    if (typeof data === "string") {
      if (typeof offset === "string") { length = offset; offset = undefined; }
      bytes = Buffer.from(data, checkedEncoding(length) || "utf8");
      pos = offset;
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


  // A directory owns a snapshot of the worker's entries. Release them on close or
  // early exit from for-await, without retaining an OS directory handle in the VM.
  class Dir {
    constructor(path, entries) {
      this.path = path;
      this._entries = entries;
      this._index = 0;
    }
    _check() {
      if (!this._entries) throw fsError("ERR_DIR_CLOSED", "Directory handle was closed", Error);
    }
    readSync() {
      this._check();
      return this._entries[this._index++] ?? null;
    }
    closeSync() { this._check(); this._entries = null; }
    _async(method, cb) {
      if (cb === undefined) return Promise.resolve().then(() => method.call(this));
      checkCallback(cb);
      proc.nextTick(() => {
        let result;
        try { result = method.call(this); } catch (err) { return cb(err); }
        cb(null, result);
      });
    }
    read(cb) { return this._async(this.readSync, cb); }
    close(cb) { return this._async(this.closeSync, cb); }
    [Symbol.asyncIterator]() {
      const dir = this;
      let done = false;
      return {
        [Symbol.asyncIterator]() { return this; },
        async next() {
          if (done) return {done:true};
          const value = await dir.read();
          if (value !== null) return {value,done:false};
          return this.return();
        },
        async return() {
          if (!done && dir._entries) dir.closeSync();
          done = true;
          return {done:true};
        },
      };
    }
  }
  if (Symbol.asyncDispose) Dir.prototype[Symbol.asyncDispose] = Dir.prototype.close;
  if (Symbol.dispose) Dir.prototype[Symbol.dispose] = Dir.prototype.closeSync;
  const fsPromises = { get constants() { return getFsConstants(); } };
  const fsMod = {
    get constants() { return getFsConstants(); },
    promises:fsPromises, Stats, Dir, Dirent, createReadStream, createWriteStream,
    existsSync(path) {
      try { return host.fsExists(toPathStr(path)); } catch { return false; }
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
      const cb = name === "close" && args.length === 1 ? () => {} : checkCallback(args.pop());
      impl(cb, ...args);
    };
    if (promise) fsPromises[name] = (...args) => request(fn, args);
  }
  method("readFile", readFile);
  method("writeFile", (cb, ...args) => writeFile(false, cb, ...args));
  method("appendFile", (cb, ...args) => writeFile(true, cb, ...args));
  method("stat", (cb, path, opts) => stat(false, cb, path, opts));
  method("lstat", (cb, path, opts) => stat(true, cb, path, opts));
  method("readdir", readdir);
  method("opendir", (cb, path, opts) => {
    const dir = toPathStr(path);
    const options = {encoding:parseEncodingOpt(opts), recursive:opts?.recursive, withFileTypes:true};
    if (!cb) return new Dir(dir, readdir(null,dir,options));
    readdir((err, entries) => err ? cb(err) : cb(null,new Dir(dir,entries)),dir,options);
  });
  method("mkdir", mkdir);
  method("mkdtemp", (cb, prefix, opts) => run("fsMkdtemp",[toPathStr(prefix)],cb,pathEncoding(opts)));
  method("rm", (cb, path, opts) => run("fsRm",[toPathStr(path),!!opts?.recursive,!!opts?.force],cb));
  method("rmdir", (cb, path) => run("fsRmdir",[toPathStr(path)],cb));
  method("unlink", (cb, path) => run("fsUnlink",[toPathStr(path)],cb));
  method("realpath", (cb, path, opts) => run("fsRealpath",[toPathStr(path)],cb,pathEncoding(opts)));
  fsMod.realpathSync.native = fsMod.realpathSync;
  fsMod.realpath.native = fsMod.realpath;
  method("rename", (cb, from, to) => run("fsRename",[toPathStr(from),toPathStr(to)],cb));
  method("copyFile", (cb, from, to, flags) => run("fsCopyFile",[toPathStr(from),toPathStr(to),checkInt(flags??0,"mode",7)],cb));
  method("access", (cb, path, mode) => run("fsAccess",[toPathStr(path),checkInt(mode??0,"mode",7)],cb));
  method("chmod", (cb, path, mode) => run("fsChmod",[toPathStr(path),fileMode(mode)],cb));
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
    if (typeof value === "number" && Number.isFinite(value)) return value < 0 ? Date.now() / 1000 : value;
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
  method("symlink", (cb, from, to) => run("fsSymlink",[toPathStr(from),toPathStr(to)],cb));
  method("readlink", (cb, path, opts) => run("fsReadlink",[toPathStr(path)],cb,pathEncoding(opts)));
  method("truncate", (cb, path, len) => run("fsTruncate",[toPathStr(path),checkInt(len??0,"len",Number.MAX_SAFE_INTEGER)],cb));
  method("open", (cb, path, flags, mode) => run("fsOpen",[toPathStr(path),fileFlags(flags),fileMode(mode??0o666)],cb), false);
  method("read", read, false);
  method("write", write, false);
  method("close", (cb, fd) => run("fsCloseFd",[fdValue(fd)],cb), false);
  method("fstat", (cb, fd, opts) => {
    const big = !!opts?.bigint;
    return run("fsFstat",[fdValue(fd),big],cb, raw => makeStats(raw,big));
  }, false);
  method("fsync", (cb, fd) => run("fsFsync",[fdValue(fd)],cb), false);
  method("fdatasync", (cb, fd) => run("fsFdatasync",[fdValue(fd)],cb), false);
  method("fchmod", (cb, fd, mode) => run("fsFchmod",[fdValue(fd),fileMode(mode)],cb), false);
  method("ftruncate", (cb, fd, len) => run("fsFtruncate",[fdValue(fd),checkInt(len??0,"len",Number.MAX_SAFE_INTEGER)],cb), false);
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
      watchers.set(id,handle._ctx.captureCallback(dispatch,"FSEVENTWRAP",true));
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
  function readPromise(fd, ...args) {
    return new Promise((resolve,reject) => fsMod.read(fd, ...args, (err, bytesRead, buffer) =>
      err ? reject(err) : resolve({bytesRead,buffer})));
  }
  function writePromise(fd, ...args) {
    return new Promise((resolve,reject) => fsMod.write(fd, ...args, (err, bytesWritten, buffer) =>
      err ? reject(err) : resolve({bytesWritten,buffer})));
  }
  fsMod.read[custom] = readPromise;
  fsMod.write[custom] = writePromise;
  fsMod.exists[custom] = path => new Promise(resolve => fsMod.exists(path, resolve));

  function iterableData(value) {
    return typeof value !== "string" && !ArrayBuffer.isView(value) &&
      (typeof value?.[Symbol.iterator] === "function" || typeof value?.[Symbol.asyncIterator] === "function");
  }
  async function writeIterable(fd, chunks, opts) {
    const options = {encoding:checkedEncoding(opts),signal:opts?.signal};
    if (options.signal?.aborted) throw abortError(options.signal);
    for await (const chunk of chunks) {
      await request(fsMod.writeFile, [fd, chunk, options]);
    }
    if (opts?.flush) await request(fsMod.fsync,[fd]);
  }
  class FileHandle extends EventEmitter {
    constructor(fd) {
      super();
      this.fd = fd;
      this._active = 0;
    }
    async _run(name, args) {
      if (this.fd < 0 || this._closing) {
        throw Object.assign(new Error("file closed"), {code:"EBADF",syscall:name});
      }
      this._active++;
      try {
        if (name === "read") return await readPromise(this.fd,...args);
        if (name === "write") return await writePromise(this.fd,...args);
        if ((name === "writeFile" || name === "appendFile") && iterableData(args[0]))
          return await writeIterable(this.fd,...args);
        return await request(fsMod[name],[this.fd,...args]);
      } finally {
        this._active--;
        if (!this._active && this._waiting) this._waiting();
      }
    }
    createReadStream(opts) { return createReadStream(undefined, {...opts,fd:this}); }
    createWriteStream(opts) { return createWriteStream(undefined, {...opts,fd:this}); }
    read(...args) { return this._run("read", args); }
    write(...args) { return this._run("write", args); }
    stat(...args) { return this._run("fstat", args); }
    truncate(len) { return this._run("ftruncate", [len]); }
    sync() { return this._run("fsync", []); }
    datasync() { return this._run("fdatasync", []); }
    chmod(mode) { return this._run("fchmod", [mode]); }
    chown(uid,gid) { return this._run("fchown", [uid,gid]); }
    utimes(atime,mtime) { return this._run("futimes", [atime,mtime]); }
    readFile(...args) { return this._run("readFile", args); }
    writeFile(...args) { return this._run("writeFile", args); }
    appendFile(...args) { return this._run("appendFile", args); }
    close() {
      if (!this._closing) {
        this._closing = this._release();
        this.emit("close");
      }
      return this._closing;
    }
    async _release() {
      if (this._active) await new Promise(resolve => { this._waiting = resolve; });
      const fd = this.fd;
      this.fd = -1;
      await request(fsMod.close,[fd]);
    }
  }
  if (Symbol.asyncDispose) FileHandle.prototype[Symbol.asyncDispose] = FileHandle.prototype.close;
  fsPromises.open = async (...args) => new FileHandle(await request(fsMod.open, args));
  for (const name of ["readFile","writeFile","appendFile"]) {
    fsPromises[name] = async (file,...args) => {
      if (file instanceof FileHandle) return file[name](...args);
      if (name !== "readFile" && iterableData(args[0])) {
        const [chunks,opts] = args;
        checkedEncoding(opts);
        if (opts?.signal?.aborted) throw abortError(opts.signal);
        const fh = await fsPromises.open(file, opts?.flag ?? (name === "appendFile" ? "a" : "w"), opts?.mode);
        try { await writeIterable(fh.fd, chunks, opts); }
        finally { await fh.close(); }
        return;
      }
      return request(fsMod[name], [toPathStr(file),...args]);
    };
  }

  // @ref LLP 0019.003#41-file-io — open asynchronously, close only after the last I/O completes.
  function openStream(s, path, opts, writing) {
    s._fs = opts.fs || fsMod;
    s._handle = opts.fd instanceof FileHandle ? opts.fd : null;
    s.fd = opts.fd == null ? null : fdValue(s._handle ? s._handle.fd : opts.fd);
    s.flags = opts.flags ?? (writing ? "w" : "r");
    s.mode = opts.mode ?? 0o666;
    s.start = s.pos = opts.start == null ? undefined : checkInt(opts.start, "start", Number.MAX_SAFE_INTEGER);
    s._emitClose = opts.emitClose !== false;
    s.autoClose = opts.autoClose !== false;
    s._opening = s.fd == null;
    if (s._opening) {
      s.path = toPathStr(path);
      fileFlags(s.flags);
      fileMode(s.mode);
      proc.nextTick(() => s._fs.open(s.path, s.flags, s.mode, (err, fd) => {
        s._opening = false;
        if (!err) s.fd = fd;
        if (s.destroyed) return s._afterOpen(err);
        if (err) return s.destroy(err);
        s.emit("open", fd);
        s.emit("ready");
        if (writing) s._pumpWrites();
        else if (s._reading) s._read(s.readableHighWaterMark);
      }));
    }
    if (opts.signal) {
      const abort = () => s.destroy(abortError(opts.signal));
      if (opts.signal.aborted) abort();
      else {
        opts.signal.addEventListener("abort", abort, {once:true});
        s._detachSignal = () => opts.signal.removeEventListener("abort", abort);
      }
    }
  }
  function closeStream(s, err, done) {
    s._detachSignal?.();
    if (s._opening) {
      s._afterOpen = openErr => closeStream(s, err || openErr, done);
      return;
    }
    if (s.fd == null) return done(err);
    const close = flushErr => {
      const finish = closeErr => done(err || flushErr || closeErr);
      if (s._handle) s._handle.close().then(() => finish(), finish);
      else s._fs.close(s.fd, finish);
      s.fd = null;
    };
    if (s._flushFile) s._fs.fsync(s.fd, close);
    else close();
  }
  function onClose(s, cb) {
    if (cb) {
      if (s.closed) proc.nextTick(cb, s.errored);
      else s.once("close", () => cb(s.errored));
    }
  }
  class ReadStream extends Readable {
    constructor(path, opts) {
      opts = typeof opts === "string" ? {encoding:opts} : opts || {};
      super({highWaterMark:checkInt(opts.highWaterMark ?? 65536,"highWaterMark")});
      this.bytesRead = 0;
      this.errored = null;
      this.end = opts.end == null || opts.end === Infinity ? Infinity : checkInt(opts.end,"end",Number.MAX_SAFE_INTEGER);
      if (opts.start > this.end)
        throw fsError("ERR_OUT_OF_RANGE", 'The value of "start" is out of range. It must be <= "end" (here: ' + this.end + '). Received ' + opts.start, RangeError);
      if (checkedEncoding(opts)) this.setEncoding(opts.encoding);
      openStream(this, path, opts, false);
    }
    get pending() { return this.fd == null; }
    _read(size) {
      if (this._opening || this.destroyed) return;
      const n = Math.min(size, 64 * 1024 * 1024, this.end - (this.pos ?? this.bytesRead) + 1);
      if (n <= 0) return this.push(null);
      this._inFlight = true;
      const buf = Buffer.allocUnsafe(n);
      this._fs.read(this.fd, buf, 0, n, this.pos, (err, count) => {
        this._inFlight = false;
        if (this.destroyed) return this._release(err);
        if (err) return this.destroy(err);
        if (this.pos != null) this.pos += count;
        this.bytesRead += count;
        this.push(count ? buf.subarray(0, count) : null);
      });
    }
    close(cb) { onClose(this, cb); this.destroy(); }
    _close() { if (this.autoClose) this.destroy(); }
    destroy(err) {
      if (this.destroyed) return this;
      this.destroyed = true;
      this.errored = err ?? null;
      this.readable = false;
      this.readableBuffer.length = this.readableLength = 0;
      if (!this._inFlight) this._release();
      return this;
    }
    _release(err) {
      closeStream(this, this.errored || err, error => proc.nextTick(() => {
        this.closed = true;
        if (error) this.emit("error", error);
        if (this._emitClose) this.emit("close");
      }));
    }
  }
  class WriteStream extends Writable {
    constructor(path, opts) {
      opts = typeof opts === "string" ? {encoding:opts} : opts || {};
      super({highWaterMark:checkInt(opts.highWaterMark ?? 65536,"highWaterMark"),defaultEncoding:checkedEncoding(opts)});
      this.bytesWritten = 0;
      // Keep the descriptor live through a pending write even after destroy().
      this._waitForWrite = true;
      this._flushFile = !!opts.flush;
      openStream(this, path, opts, true);
    }
    get autoClose() { return this._autoDestroy; }
    set autoClose(v) { this._autoDestroy = v; }
    get pending() { return this.fd == null; }
    _write(chunk, enc, done) {
      let offset = 0;
      const write = () => this._fs.write(this.fd, chunk, offset, chunk.length - offset, this.pos, (err, n) => {
        if (err) return done(err);
        if (!n && chunk.length) return done(fsError("ERR_FS_WRITE_ZERO", "Unable to write file", Error));
        this.bytesWritten += n;
        offset += n;
        if (this.pos != null) this.pos += n;
        if (offset === chunk.length || this.destroyed) return done();
        proc.nextTick(write);
      });
      write();
    }
    _destroy(err, done) { closeStream(this, err, done); }
    close(cb) {
      onClose(this, cb);
      if (this.writableFinished) return this.destroy();
      if (!this.autoClose) this.once("finish", () => this.destroy());
      this.end();
    }
  }
  function createReadStream(path, opts) { return new ReadStream(path, opts); }
  function createWriteStream(path, opts) { return new WriteStream(path, opts); }
  createReadStream.prototype = ReadStream.prototype;
  createWriteStream.prototype = WriteStream.prototype;
  fsMod.ReadStream = createReadStream;
  fsMod.WriteStream = createWriteStream;

  modules["node:path"] = pathMod;
  modules["node:path/posix"] = posix;
  modules["node:path/win32"] = win32;
  modules["node:os"] = osMod;
  modules["node:url"] = urlMod;
  modules["node:fs"] = fsMod;
  modules["node:fs/promises"] = fsPromises;

  handle._ctx.pathDirname = pathDirname;
  handle._ctx.pathResolve = pathResolve;
  handle._ctx.fileURLToPath = fileURLToPath;
  handle._ctx.pathToFileURL = pathToFileURL;
  handle._ctx.readFileSync = readFileSync;
  if (handle._ctx.proc.argv[1]) {
    globalThis.__ibex_main_url = pathToFileURL(handle._ctx.proc.argv[1]).href;
  }
  return { received, invalidType, fsError, checkInt, toPathStr, parseEncodingOpt, abortError };
}
