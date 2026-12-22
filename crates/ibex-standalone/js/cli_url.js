// Parts adapted from Node.js v26.7.0 lib/url.js (see cli_url.LICENSE).
// @ref LLP 0019.003#31-paths — share file URL conversion across module
// loading, filesystem calls and child processes in both CLI hosts.
export function init(host, handle, files) {
  const ctx = handle._ctx;
  const {modules,proc,Buffer} = ctx;
  const {URL,URLSearchParams} = globalThis;

  // @ref LLP 0019.003#3-built-in-identity-and-discovery — node:util exposes the MIME
  // parser and its live, insertion-ordered parameter list independently of Fetch.
  const invalidToken = /[^!#$%&'*+.^_\x60|~0-9A-Za-z-]/;
  const invalidValue = /[^\t\x20-\x7e\x80-\xff]/;
  const httpSpace = /[\t\n\r ]/;
  const asString = value => "".concat(value);
  function mimeError(kind,input,index) {
    const at = index >= 0 ? " at " + index : "";
    const error = new TypeError('The MIME syntax for a ' + kind + ' in "' + input + '" is invalid' + at);
    error.code = "ERR_INVALID_MIME_SYNTAX";
    Object.defineProperty(error,"toString",{configurable:true,writable:true,value() {
      return this.name + " [" + this.code + "]: " + this.message;
    }});
    throw error;
  }
  function mimeToken(kind,value,input = value) {
    const index = value.search(invalidToken);
    if (!value || index >= 0) mimeError(kind,input,index);
    return value.toLowerCase();
  }
  class MIMEParams {
    #values = new Map();
    get(name) { return this.#values.get(asString(name).toLowerCase()) ?? null; }
    has(name) { return this.#values.has(asString(name).toLowerCase()); }
    delete(name) { this.#values.delete(asString(name).toLowerCase()); }
    set(name,value) {
      name = mimeToken("parameter name",asString(name));
      value = asString(value);
      const index = value.search(invalidValue);
      if (index >= 0) mimeError("parameter value",value,index);
      this.#values.set(name,value);
    }
    entries() { return this.#values.entries(); }
    keys() { return this.#values.keys(); }
    values() { return this.#values.values(); }
    toString() {
      const parts = [];
      for (const [name,value] of this.#values) {
        const encoded = value && !invalidToken.test(value) ? value :
          '"' + value.replace(/["\\]/g,'\\$&') + '"';
        parts.push(name + "=" + encoded);
      }
      return parts.join(";");
    }
    toJSON() { return this.toString(); }
  }
  Object.defineProperty(MIMEParams.prototype,Symbol.iterator,{
    value:MIMEParams.prototype.entries,writable:true,configurable:true,
  });
  function parseParams(params,s,i) {
    while (i < s.length) {
      i++;
      while (i < s.length && httpSpace.test(s[i])) i++;
      const begin = i;
      while (i < s.length && s[i] !== "=" && s[i] !== ";") i++;
      if (s[i] !== "=") continue;
      const name = s.slice(begin,i++);
      let value = "";
      if (s[i] === '"') {
        i++;
        while (i < s.length && s[i] !== '"') {
          if (s[i] === "\\" && i + 1 < s.length) i++;
          value += s[i++];
        }
        while (i < s.length && s[i] !== ";") i++;
      } else {
        const start = i;
        while (i < s.length && s[i] !== ";") i++;
        let end = i;
        while (end > start && httpSpace.test(s[end-1])) end--;
        if (end === start) continue;
        value = s.slice(start,end);
      }
      if (name && !invalidToken.test(name) && !invalidValue.test(value) && !params.has(name))
        params.set(name,value);
    }
  }
  class MIMEType {
    #type;
    #subtype;
    #params = new MIMEParams();
    constructor(input) {
      const s = asString(input);
      let start = 0;
      while (start < s.length && httpSpace.test(s[start])) start++;
      const slash = s.indexOf("/",start);
      if (slash < 0) mimeError("type",s,-1);
      this.#type = mimeToken("type",s.slice(start,slash),s);
      const semi = s.indexOf(";",slash+1);
      let end = semi < 0 ? s.length : semi;
      while (end > slash+1 && httpSpace.test(s[end-1])) end--;
      this.#subtype = mimeToken("subtype",s.slice(slash+1,end),s);
      if (semi >= 0) parseParams(this.#params,s,semi);
    }
    get type() { return this.#type; }
    set type(value) { this.#type = mimeToken("type",asString(value)); }
    get subtype() { return this.#subtype; }
    set subtype(value) { this.#subtype = mimeToken("subtype",asString(value)); }
    get essence() { return this.#type + "/" + this.#subtype; }
    get params() { return this.#params; }
    toString() {
      const tail = this.#params.toString();
      return tail ? this.essence + ";" + tail : this.essence;
    }
    toJSON() { return this.toString(); }
  }
  ctx.textUtilities = {
    MIMEType, MIMEParams,
    toUSVString(value) { return asString(value).toWellFormed(); },
    convertProcessSignalToExitCode(signalCode) {
      const signals = modules["node:os"].constants.signals;
      if (typeof signalCode !== "string" || !Object.hasOwn(signals,signalCode))
        throw Object.assign(new TypeError("Invalid signalCode"),{code:"ERR_INVALID_ARG_VALUE"});
      return 128 + signals[signalCode];
    },
  };
  const {posix,win32} = modules["node:path"];
  const windows = options => options?.windows ?? (proc.platform === "win32");
  const badType = (name,type,value) => ctx.argumentTypeError(name,type,value);
  const invalidURL = input => Object.assign(new TypeError("Invalid URL"), {code:"ERR_INVALID_URL",input});
  function invalidPath(url,reason) {
    return Object.assign(new TypeError("File URL path " + reason), {code:"ERR_INVALID_FILE_URL_PATH",input:url});
  }

  // Apply the host parser only to the domain. A domain argument cannot
  // introduce credentials or a port into a URL.
  function asciiLabels(name) {
    if (!/[^\x00-\x7f]/.test(name)) return name;
    const mapped = name.normalize("NFKC").replace(/[\u00ad\u034f\u200b\ufeff]/g,"").toLowerCase().normalize("NFC");
    return modules["node:punycode"].toASCII(mapped);
  }
  function domainName(value,unicode) {
    const part = String(value).replace(/[\n\t\r]/g,"").split(/[\\/?#]/,1)[0];
    if (!part) return "";
    const punycode = modules["node:punycode"];
    try {
      let name = part.includes("%") ? decodeURIComponent(part) : part;
      name = asciiLabels(name);
      if (!name || /[\x00-\x20\x7f#%/<>?@\\^|]/.test(name)) return "";
      if (/[:\[\]]/.test(name) && !/^\[[a-f0-9:.]+\]$/i.test(name)) return "";
      const ascii = new URL("http://" + name + "/").hostname;
      if (unicode && ascii.includes("xn--")) {
        try {
          const decoded = punycode.toUnicode(ascii);
          if (!/[\x00-\x20\x7f-\x9f]/.test(decoded) && punycode.toASCII(decoded) === ascii) return decoded;
        } catch {}
      }
      return ascii;
    } catch { return ""; }
  }
  function requireDomain(count) {
    if (!count) throw Object.assign(new TypeError('The "domain" argument must be specified'),{code:"ERR_MISSING_ARGS"});
  }
  function domainToASCII(domain) {
    requireDomain(arguments.length);
    return domainName(domain,false);
  }
  function domainToUnicode(domain) {
    requireDomain(arguments.length);
    return domainName(domain,true);
  }

  function parseURL(input) {
    try { return new URL(input); }
    catch { throw invalidURL(input); }
  }
  function asFileURL(input) {
    if (typeof input === "string") input = parseURL(input);
    else if (!(input instanceof URL)) throw badType("path","string or an instance of URL",input);
    if (input.protocol !== "file:") throw Object.assign(
      new TypeError("The URL must be of scheme file"),{code:"ERR_INVALID_URL_SCHEME"});
    return input;
  }
  // Decode escapes as bytes without interpreting their encoding. Retain
  // literal percent signs that don't introduce a complete hex pair.
  function unescapeBytes(text,query,spaces) {
    const bytes = Buffer.from(text,query ? "latin1" : "utf8");
    let out = 0;
    for (let i = 0; i < bytes.length; i++) {
      if (bytes[i] === 37 && i + 2 < bytes.length) {
        const pair = String.fromCharCode(bytes[i+1],bytes[i+2]);
        if (/^[a-f0-9]{2}$/i.test(pair)) {
          bytes[out++] = parseInt(pair,16);
          i += 2;
          continue;
        }
      }
      bytes[out++] = spaces && bytes[i] === 43 ? 32 : bytes[i];
    }
    return bytes.subarray(0,out);
  }
  // @ref LLP 0019.003#31-paths — query strings map an unsupported
  // scalar to an empty value. Loaders distinguish that from a missing key.
  function queryStrings() {
    function qsEscape(value) {
      const text = typeof value === "string" ? value : `${value}`;
      if (!/[^a-zA-Z0-9_.!~*'()-]/.test(text)) return text;
      try { return encodeURIComponent(text); }
      catch (err) {
        if (err.name !== "URIError") throw err;
        // The legacy encoder takes the low ten bits of the following
        // code unit even for a mismatched pair. A final surrogate fails.
        let fixed = "", start = 0;
        for (let i = 0; i < text.length; i++) {
          const unit = text.charCodeAt(i);
          if (unit < 0xd800 || unit > 0xdfff) continue;
          if (i + 1 === text.length) throw Object.assign(err,{code:"ERR_INVALID_URI"});
          fixed += text.slice(start,i) + String.fromCharCode(
            0xd800 | (unit & 1023), 0xdc00 | (text.charCodeAt(++i) & 1023));
          start = i + 1;
        }
        return encodeURIComponent(fixed + text.slice(start));
      }
    }
    function unescapeBuffer(text,spaces) {
      return unescapeBytes(text,true,spaces);
    }
    function qsUnescape(text,spaces) {
      try { return decodeURIComponent(text); }
      catch { return unescapeBuffer(text,spaces).toString(); }
    }
    function stringify(obj,sep,eq,options) {
      if (!obj || typeof obj !== "object") return "";
      const custom = options?.encodeURIComponent;
      const encode = typeof custom === "function" ? custom : api.escape;
      function encodeValue(value) {
        const t = typeof value;
        if (t === "string") return encode(value);
        return encode(t === "boolean" || t === "bigint" || Number.isFinite(value)
          ? String(value) : "");
      }
      const parts = [];
      for (const key of Object.keys(obj)) {
        const prefix = encode(key) + (eq || "=");
        const value = obj[key];
        if (Array.isArray(value)) {
          const n = value.length;
          for (let i = 0; i < n; i++) parts.push(prefix + encodeValue(value[i]));
        } else parts.push(prefix + encodeValue(value));
      }
      return parts.join(sep || "&");
    }
    function parse(text,sep,eq,options) {
      const result = Object.create(null);
      if (!text || typeof text !== "string") return result;
      sep = String(sep || "&");
      eq = String(eq || "=");
      const limit = options?.maxKeys;
      let left = typeof limit === "number" ? limit : 1000;
      const custom = options?.decodeURIComponent;
      const decode = typeof custom === "function" ? custom : api.unescape;
      // Never scan a long suffix that maxKeys may exclude.
      const plain = decode === qsUnescape && text.length <= 1024 && !text.includes("+") && !text.includes("%");
      function component(raw) {
        if (!raw) return "";
        if (raw.includes("+")) raw = raw.replaceAll("+",decode === qsUnescape ? " " : "%20");
        if (decode === qsUnescape && (!raw.includes("%") || !/%[0-9a-fA-F]{2}/.test(raw))) return raw;
        try { return decode(raw); }
        catch { return api.unescape(raw,true); }
      }
      // Bound the scan before splitting. Empty fields also consume a slot.
      let start = 0;
      while (start < text.length) {
        const next = sep.length ? text.indexOf(sep,start) : -1;
        const part = text.slice(start,next < 0 ? text.length : next);
        if (part) {
          const split = part.indexOf(eq);
          let key = split < 0 ? part : part.slice(0,split);
          let value = split < 0 ? "" : part.slice(split + eq.length);
          if (!plain) {
            key = component(key);
            value = component(value);
          }
          if (!Object.hasOwn(result,key)) result[key] = value;
          else if (Array.isArray(result[key])) result[key].push(value);
          else result[key] = [result[key],value];
        }
        if (next < 0 || --left === 0) break;
        start = next + sep.length;
      }
      return result;
    }
    const api = {unescapeBuffer,unescape:qsUnescape,escape:qsEscape,stringify,encode:stringify,parse,decode:parse};
    return api;
  }
  modules["node:querystring"] = queryStrings();

  function fromFileURL(input,options,binary) {
    const url = asFileURL(input);
    const win = windows(options);
    const host = url.hostname;
    if (!win && host) throw Object.assign(
      new TypeError('File URL host must be "localhost" or empty on ' + proc.platform),{code:"ERR_INVALID_FILE_URL_HOST"});
    let path = url.pathname;
    if (!binary && (win ? /%(2f|5c)/i : /%2f/i).test(path))
      throw invalidPath(url,"must not include encoded " + (win ? "\\ or " : "") + "/ characters");
    if (win) path = path.replaceAll("/","\\");
    const decoded = binary ? unescapeBytes(path) : decodeURIComponent(path);
    if (!win) return decoded;
    if (host) {
      const prefix = "\\\\" + domainToUnicode(host);
      return binary ? Buffer.concat([Buffer.from(prefix),decoded]) : prefix + decoded;
    }
    const drive = binary ? decoded[1] : decoded.charCodeAt(1);
    const colon = binary ? decoded[2] : decoded.charCodeAt(2);
    if (!((drive | 32) >= 97 && (drive | 32) <= 122 && colon === 58)) throw invalidPath(url,"must be absolute");
    return decoded.slice(1);
  }
  function fileURLToPath(input,options) { return fromFileURL(input,options,false); }
  function fileURLToPathBuffer(input,options) { return fromFileURL(input,options,true); }

  function encodePath(path) {
    return encodeURI(path.toWellFormed()).replace(/#/g,"%23").replace(/\?/g,"%3F").replace(/~/g,"%7E");
  }
  function pathToFileURL(path,options) {
    if (typeof path !== "string") throw badType("path","string",path);
    const win = windows(options);
    if (!win) {
      let full = posix.resolve(path);
      if (path.endsWith("/") && full !== "/") full += "/";
      return new URL("file://" + encodePath(full));
    }
    if (path.startsWith("\\\\?\\")) {
      path = path.slice(4);
      if (path.startsWith("UNC\\")) path = "\\\\" + path.slice(4);
    }
    const unc = path.startsWith("\\\\");
    let full = unc ? path : win32.resolve(path);
    if (full.startsWith("\\\\")) {
      const end = full.indexOf("\\",2);
      if (end < 3) {
        const reason = end < 0 ? "Missing UNC resource path" : "Missing UNC server";
        throw Object.assign(new TypeError("The argument 'path' " + reason + ". Received " +
          modules["node:util"].inspect(path)), {code:"ERR_INVALID_ARG_VALUE"});
      }
      const hostname = domainToASCII(full.slice(2,end));
      if (!hostname) throw invalidURL(path);
      return new URL("file://" + hostname + encodePath(full.slice(end).replaceAll("\\","/")));
    }
    full = full.replaceAll("\\","/");
    if (/[\\/]$/.test(path) && !full.endsWith("/")) full += "/";
    return new URL("file://" + (full.startsWith("/") ? "" : "/") + encodePath(full));
  }

  // @ref LLP 0019.003#6-source-loader — package names select the install
  // root. A resolved URL selects the closest manifest to the target file.
  // Neither lookup imports an entry point or re-enters a loader hook.
  if (ctx.standalone) {
    const {dirname, basename, join, isAbsolute, toNamespacedPath, sep} = modules["node:path"];
    const {readFileSync, statSync, realpathSync} = modules["node:fs"];
    const parse = JSON.parse;
    function stat(path) { return statSync(path, {throwIfNoEntry:false}); }
    function scope(dir) {
      while (basename(dir) !== "node_modules") {
        const path = join(dir, "package.json");
        if (stat(path)?.isFile()) {
          const source = readFileSync(path, "utf8");
          let config;
          try { config = parse(source.replace(/^\uFEFF/, "")); }
          catch (e) { if (!(e instanceof SyntaxError)) throw e; }
          if (config && typeof config === "object" && !Array.isArray(config)) return {path, config};
          throw Object.assign(new Error("Invalid package config " + path + "."),
            {code:"ERR_INVALID_PACKAGE_CONFIG"});
        }
        const parent = dirname(dir);
        if (parent === dir) break;
        dir = parent;
      }
    }
    ctx.packageScope = scope;
    function fromPackage(spec, parent) {
      const scoped = spec.startsWith("@");
      const slash = spec.indexOf("/");
      const end = scoped ? spec.indexOf("/", slash + 1) : slash;
      const name = end < 0 ? spec : spec.slice(0, end);
      if ((scoped && slash < 0) || name.startsWith(".") || /[%\\]/.test(name))
        throw Object.assign(new TypeError('Invalid module "' + spec +
          '" is not a valid package name imported from ' + fileURLToPath(parent)),
          {code:"ERR_INVALID_MODULE_SPECIFIER"});
      if (parent.protocol !== "file:")
        throw invalidURL(parent.pathname.startsWith("/") ? parent.href : "./package.json");
      const base = fileURLToPath(parent);
      const owner = scope(base.endsWith(sep) ? base : dirname(base));
      if (owner?.config?.name === name && owner.config.exports != null)
        return toNamespacedPath(owner.path);
      // Retain URL semantics for fragment and query delimiters. Only
      // the directory must exist, even for a package without a manifest.
      let dir = new URL(".", parent);
      const suffix = "/package.json";
      for (;;) {
        const candidate = new URL("node_modules/" + name + suffix, dir);
        const path = fileURLToPath(candidate);
        const root = path.slice(0, -suffix.length);
        if (stat(root)?.isDirectory()) {
          if (name) return toNamespacedPath(path);
          const index = join(root, "index.js");
          if (stat(index)?.isFile()) return toNamespacedPath(scope(root)?.path ?? index);
          throw Object.assign(new Error("Cannot find package '" + index + "' imported from " + base),
            {code:"ERR_MODULE_NOT_FOUND"});
        }
        const up = new URL(scoped ? "../../../../" : "../../../", candidate);
        if (up.pathname.length >= dir.pathname.length) break;
        dir = up;
      }
      throw Object.assign(new Error("Cannot find package '" + name + "' imported from " + base),
        {code:"ERR_MODULE_NOT_FOUND"});
    }
    ctx.findPackageJSON = function findPackageJSON(specifier, base = "data:") {
      if (arguments.length === 0)
        throw Object.assign(new TypeError('The "specifier" argument must be specified'), {code:"ERR_MISSING_ARGS"});
      let spec;
      try { spec = `${specifier}`; }
      catch { throw badType("specifier","string",specifier); }
      let parent = base;
      if (!(base instanceof URL)) {
        if (typeof base !== "string") throw badType("base","string",base);
        parent = isAbsolute(base) ? pathToFileURL(base) : parseURL(base);
      }
      let target;
      if (/^[a-z][a-z\d+.-]*:/i.test(spec)) target = parseURL(spec);
      else if ((spec || parent.protocol !== "data:") && !/^(\.{1,2}(\/|$)|\/)/.test(spec))
        return fromPackage(spec, parent);
      else {
        try { if (spec) target = new URL(spec, parent); }
        catch (e) { if (!(e instanceof TypeError)) throw e; }
        if (!target) {
          throw Object.assign(new TypeError('Failed to resolve module specifier "' + spec + '" from "' +
            parent.href + '": Invalid relative URL or base scheme is not hierarchical.'),
            {code:"ERR_UNSUPPORTED_RESOLVE_REQUEST"});
        }
      }
      const origin = parent.protocol === "file:" ? fileURLToPath(parent) : parent.href;
      if (/%(?:2f|5c)/i.test(target.pathname))
        throw Object.assign(new TypeError('Invalid module "' + target.pathname +
          '" must not include encoded "/" or "\\" characters imported from ' + origin),
          {code:"ERR_INVALID_MODULE_SPECIFIER"});
      let path = fileURLToPath(target);
      if (path.endsWith(sep)) return toNamespacedPath(scope(path)?.path ?? path);
      const info = stat(path);
      if (!info)
        throw Object.assign(new Error("Cannot find module '" + path + "' imported from " + origin),
          {code:"ERR_MODULE_NOT_FOUND",url:target.href});
      if (info.isFile()) path = realpathSync(path);
      return toNamespacedPath(scope(dirname(path))?.path ?? path);
    };
  }

  // @ref LLP 0019.003#52-http-client — preserve enumerable options, even
  // when the caller copied a URL and lost its prototype accessors.
  function urlToHttpOptions(url) {
    if (url === null || typeof url !== "object") throw badType("url","object",url);
    const {protocol,hostname,hash,search,pathname,href,port,username,password} = url;
    const opts = Object.assign(Object.create(null),url,{
      protocol,hostname:typeof hostname === "string" && hostname.startsWith("[") ? hostname.slice(1,-1) : hostname,
      hash,search,pathname,path:(pathname || "") + (search || ""),href,
    });
    if (port !== "") opts.port = Number(port);
    if (username || password) opts.auth = decodeURIComponent(username) + ":" + decodeURIComponent(password);
    return opts;
  }

  function formatUrl(input,options) {
    if (typeof input === "string") input = parseUrl(input);
    if (!input || typeof input !== "object") throw badType("urlObject","one of type object or string",input);
    if (input instanceof URL) {
      if (options == null) options = {};
      if (typeof options !== "object" || Array.isArray(options)) throw badType("options","object",options);
      const copy = new URL(input.href);
      if (!(options.auth ?? true)) copy.username = copy.password = "";
      if (!(options.fragment ?? true)) copy.hash = "";
      if (!(options.search ?? true)) copy.search = "";
      const href = copy.href;
      const name = copy.hostname;
      if (!name || !(/[^\x00-\x7f]/.test(name) || options.unicode && name.includes("xn--"))) return href;
      const replacement = domainName(name,!!options.unicode);
      const auth = copy.username || copy.password ? copy.username.length + (copy.password ? copy.password.length + 1 : 0) + 1 : 0;
      const index = copy.protocol.length + 2 + auth;
      return !replacement || !href.startsWith(name,index) ? href :
        href.slice(0,index) + replacement + href.slice(index+name.length);
    }
    return Url.prototype.format.call(input);
  }

  // @ref LLP 0019.003#31-paths — legacy references can be relative on
  // both sides. Keep Node's Url algorithm separate from WHATWG URL.
  // Adapted from Node.js v26.7.0, lib/url.js lines 77–1014. These
  // operations use the CLI's own validators, stack and string codecs.
  function Url() {
    this.protocol = null;
    this.slashes = null;
    this.auth = null;
    this.host = null;
    this.port = null;
    this.hostname = null;
    this.hash = null;
    this.search = null;
    this.query = null;
    this.pathname = null;
    this.path = null;
    this.href = null;
  }

  // Reference: RFC 3986, RFC 1808, RFC 2396

  // define these here so at least they only have to be
  // compiled once on the first module load.
  const protocolPattern = /^[a-z0-9.+-]+:/i;
  const portPattern = /:[0-9]*$/;
  const hostPattern = /^\/\/[^@/]+@[^@/]+/;

  // Special case for a simple path URL
  const simplePathPattern = /^(\/\/?(?!\/)[^?\s]*)(\?[^\s]*)?$/;

  const hostnameMaxLen = 255;

  const CHAR_SPACE = 32;
  const CHAR_TAB = 9;
  const CHAR_CARRIAGE_RETURN = 13;
  const CHAR_LINE_FEED = 10;
  const CHAR_NO_BREAK_SPACE = 160;
  const CHAR_ZERO_WIDTH_NOBREAK_SPACE = 65279;
  const CHAR_HASH = 35;
  const CHAR_FORWARD_SLASH = 47;
  const CHAR_LEFT_SQUARE_BRACKET = 91;
  const CHAR_RIGHT_SQUARE_BRACKET = 93;
  const CHAR_LEFT_ANGLE_BRACKET = 60;
  const CHAR_RIGHT_ANGLE_BRACKET = 62;
  const CHAR_LEFT_CURLY_BRACKET = 123;
  const CHAR_RIGHT_CURLY_BRACKET = 125;
  const CHAR_QUESTION_MARK = 63;
  const CHAR_DOUBLE_QUOTE = 34;
  const CHAR_SINGLE_QUOTE = 39;
  const CHAR_PERCENT = 37;
  const CHAR_SEMICOLON = 59;
  const CHAR_BACKWARD_SLASH = 92;
  const CHAR_CIRCUMFLEX_ACCENT = 94;
  const CHAR_GRAVE_ACCENT = 96;
  const CHAR_VERTICAL_LINE = 124;
  const CHAR_AT = 64;
  const CHAR_COLON = 58;
  const hostlessProtocol = new Set(["javascript","javascript:"]);
  const slashedProtocol = new Set(["http","http:","https","https:","ftp","ftp:","gopher","gopher:","file","file:","ws","ws:","wss","wss:"]);
  const unsafeProtocol = hostlessProtocol;
  const ObjectAssign = Object.assign;
  const ObjectKeys = Object.keys;
  const StringPrototypeAt = Function.call.bind(String.prototype.at);
  const StringPrototypeCharCodeAt = Function.call.bind(String.prototype.charCodeAt);
  const StringPrototypeSlice = Function.call.bind(String.prototype.slice);
  const StringPrototypeIndexOf = Function.call.bind(String.prototype.indexOf);
  const StringPrototypeReplaceAll = Function.call.bind(String.prototype.replaceAll);
  const ArrayPrototypeJoin = Function.call.bind(Array.prototype.join);

  // A package call does not consume the application's one warning.
  function insideDependency() {
    return host.callSites(6).some(site => /(?:^|[\\/])node_modules[\\/]/.test(site.scriptName));
  }
  let parseWarned = false;
  function parseUrl(url, parseQueryString, slashesDenoteHost) {
    if (!parseWarned && !insideDependency()) {
      parseWarned = true;
      proc.emitWarning(
        '`url.parse()` behavior is not standardized and prone to ' +
        'errors that have security implications. Use the WHATWG URL API ' +
        'instead. CVEs are not issued for `url.parse()` vulnerabilities.',
        'DeprecationWarning',
        'DEP0169',
      );
    }

    if (url instanceof Url) return url;

    const urlObject = new Url();
    urlObject.parse(url, parseQueryString, slashesDenoteHost);
    return urlObject;
  }

  function isIpv6Hostname(hostname) {
    return (
      StringPrototypeCharCodeAt(hostname, 0) === CHAR_LEFT_SQUARE_BRACKET &&
      StringPrototypeCharCodeAt(hostname, hostname.length - 1) ===
      CHAR_RIGHT_SQUARE_BRACKET
    );
  }

  // This prevents some common spoofing bugs due to our use of IDNA toASCII. For
  // compatibility, the set of characters we use here is the *intersection* of
  // "forbidden host code point" in the WHATWG URL Standard [1] and the
  // characters in the host parsing loop in Url.prototype.parse, with the
  // following additions:
  //
  // - ':' since this could cause a "protocol spoofing" bug
  // - '@' since this could cause parts of the hostname to be confused with auth
  // - '[' and ']' since this could cause a non-IPv6 hostname to be interpreted
  //   as IPv6 by isIpv6Hostname above
  //
  // [1]: https://url.spec.whatwg.org/#forbidden-host-code-point
  const forbiddenHostChars = /[\0\t\n\r #%/:<>?@[\\\]^|]/;
  // For IPv6, permit '[', ']', and ':'.
  const forbiddenHostCharsIpv6 = /[\0\t\n\r #%/<>?@\\^|]/;

  Url.prototype.parse = function parse(url, parseQueryString, slashesDenoteHost) {
    if (typeof url !== "string") throw badType("url","string",url);

    // Copy chrome, IE, opera backslash-handling behavior.
    // Back slashes before the query string get converted to forward slashes
    // See: https://code.google.com/p/chromium/issues/detail?id=25916
    let hasHash = false;
    let hasAt = false;
    let start = -1;
    let end = -1;
    let rest = '';
    let lastPos = 0;
    for (let i = 0, inWs = false, split = false; i < url.length; ++i) {
      const code = url.charCodeAt(i);

      // Find first and last non-whitespace characters for trimming
      const isWs = code < 33 ||
                   code === CHAR_NO_BREAK_SPACE ||
                   code === CHAR_ZERO_WIDTH_NOBREAK_SPACE;
      if (start === -1) {
        if (isWs)
          continue;
        lastPos = start = i;
      } else if (inWs) {
        if (!isWs) {
          end = -1;
          inWs = false;
        }
      } else if (isWs) {
        end = i;
        inWs = true;
      }

      // Only convert backslashes while we haven't seen a split character
      if (!split) {
        switch (code) {
          case CHAR_AT:
            hasAt = true;
            break;
          case CHAR_HASH:
            hasHash = true;
          // Fall through
          case CHAR_QUESTION_MARK:
            split = true;
            break;
          case CHAR_BACKWARD_SLASH:
            if (i - lastPos > 0)
              rest += url.slice(lastPos, i);
            rest += '/';
            lastPos = i + 1;
            break;
        }
      } else if (!hasHash && code === CHAR_HASH) {
        hasHash = true;
      }
    }

    // Check if string was non-empty (including strings with only whitespace)
    if (start !== -1) {
      if (lastPos === start) {
        // We didn't convert any backslashes

        if (end === -1) {
          if (start === 0)
            rest = url;
          else
            rest = url.slice(start);
        } else {
          rest = url.slice(start, end);
        }
      } else if (end === -1 && lastPos < url.length) {
        // We converted some backslashes and have only part of the entire string
        rest += url.slice(lastPos);
      } else if (end !== -1 && lastPos < end) {
        // We converted some backslashes and have only part of the entire string
        rest += url.slice(lastPos, end);
      }
    }

    if (!slashesDenoteHost && !hasHash && !hasAt) {
      // Try fast path regexp
      const simplePath = simplePathPattern.exec(rest);
      if (simplePath) {
        this.path = rest;
        this.href = rest;
        this.pathname = simplePath[1];
        if (simplePath[2]) {
          this.search = simplePath[2];
          if (parseQueryString) {
            this.query = modules['node:querystring'].parse(this.search.slice(1));
          } else {
            this.query = this.search.slice(1);
          }
        } else if (parseQueryString) {
          this.search = null;
          this.query = Object.create(null);
        }
        return this;
      }
    }

    let proto = protocolPattern.exec(rest);
    let lowerProto;
    if (proto) {
      proto = proto[0];
      lowerProto = proto.toLowerCase();
      this.protocol = lowerProto;
      rest = rest.slice(proto.length);
    }

    // Figure out if it's got a host
    // user@server is *always* interpreted as a hostname, and url
    // resolution will treat //foo/bar as host=foo,path=bar because that's
    // how the browser resolves relative URLs.
    let slashes;
    if (slashesDenoteHost || proto || hostPattern.test(rest)) {
      slashes = rest.charCodeAt(0) === CHAR_FORWARD_SLASH &&
                rest.charCodeAt(1) === CHAR_FORWARD_SLASH;
      if (slashes && !(proto && hostlessProtocol.has(lowerProto))) {
        rest = rest.slice(2);
        this.slashes = true;
      }
    }

    if (!hostlessProtocol.has(lowerProto) &&
        (slashes || (proto && !slashedProtocol.has(proto)))) {

      // there's a hostname.
      // the first instance of /, ?, ;, or # ends the host.
      //
      // If there is an @ in the hostname, then non-host chars *are* allowed
      // to the left of the last @ sign, unless some host-ending character
      // comes *before* the @-sign.
      // URLs are obnoxious.
      //
      // ex:
      // http://a@b@c/ => user:a@b host:c
      // http://a@b?@c => user:a host:b path:/?@c

      let hostEnd = -1;
      let atSign = -1;
      let nonHost = -1;
      for (let i = 0; i < rest.length; ++i) {
        switch (rest.charCodeAt(i)) {
          case CHAR_TAB:
          case CHAR_LINE_FEED:
          case CHAR_CARRIAGE_RETURN:
            // WHATWG URL removes tabs, newlines, and carriage returns. Let's do that too.
            rest = rest.slice(0, i) + rest.slice(i + 1);
            i -= 1;
            break;
          case CHAR_SPACE:
          case CHAR_DOUBLE_QUOTE:
          case CHAR_PERCENT:
          case CHAR_SINGLE_QUOTE:
          case CHAR_SEMICOLON:
          case CHAR_LEFT_ANGLE_BRACKET:
          case CHAR_RIGHT_ANGLE_BRACKET:
          case CHAR_BACKWARD_SLASH:
          case CHAR_CIRCUMFLEX_ACCENT:
          case CHAR_GRAVE_ACCENT:
          case CHAR_LEFT_CURLY_BRACKET:
          case CHAR_VERTICAL_LINE:
          case CHAR_RIGHT_CURLY_BRACKET:
            // Characters that are never ever allowed in a hostname from RFC 2396
            if (nonHost === -1)
              nonHost = i;
            break;
          case CHAR_HASH:
          case CHAR_FORWARD_SLASH:
          case CHAR_QUESTION_MARK:
            // Find the first instance of any host-ending characters
            if (nonHost === -1)
              nonHost = i;
            hostEnd = i;
            break;
          case CHAR_AT:
            // At this point, either we have an explicit point where the
            // auth portion cannot go past, or the last @ char is the decider.
            atSign = i;
            nonHost = -1;
            break;
        }
        if (hostEnd !== -1)
          break;
      }
      start = 0;
      if (atSign !== -1) {
        this.auth = decodeURIComponent(rest.slice(0, atSign));
        start = atSign + 1;
      }
      if (nonHost === -1) {
        this.host = rest.slice(start);
        rest = '';
      } else {
        this.host = rest.slice(start, nonHost);
        rest = rest.slice(nonHost);
      }

      // pull out port.
      this.parseHost();

      // We've indicated that there is a hostname,
      // so even if it's empty, it has to be present.
      if (typeof this.hostname !== 'string')
        this.hostname = '';

      const hostname = this.hostname;

      // If hostname begins with [ and ends with ]
      // assume that it's an IPv6 address.
      const ipv6Hostname = isIpv6Hostname(hostname);

      // validate a little.
      if (!ipv6Hostname) {
        rest = getHostname(this, rest, hostname, url);
      }

      if (this.hostname.length > hostnameMaxLen) {
        this.hostname = '';
      } else {
        // Hostnames are always lower case.
        this.hostname = this.hostname.toLowerCase();
      }

      if (this.hostname !== '') {
        if (ipv6Hostname) {
          if (forbiddenHostCharsIpv6.test(this.hostname)) {
            throw invalidURL(url);
          }
        } else {
          // IDNA Support: Returns a punycoded representation of "domain".
          // It only converts parts of the domain name that
          // have non-ASCII characters, i.e. it doesn't matter if
          // you call it with a domain that already is ASCII-only.
          this.hostname = asciiLabels(this.hostname);

          // Prevent two potential routes of hostname spoofing.
          // 1. If this.hostname is empty, it must have become empty due to toASCII
          //    since we checked this.hostname above.
          // 2. If any of forbiddenHostChars appears in this.hostname, it must have
          //    also gotten in due to toASCII. This is since getHostname would have
          //    filtered them out otherwise.
          // Rather than trying to correct this by moving the non-host part into
          // the pathname as we've done in getHostname, throw an exception to
          // convey the severity of this issue.
          if (this.hostname === '' || forbiddenHostChars.test(this.hostname)) {
            throw invalidURL(url);
          }
        }
      }

      const p = this.port ? ':' + this.port : '';
      const h = this.hostname || '';
      this.host = h + p;

      // strip [ and ] from the hostname
      // the host field still retains them, though
      if (ipv6Hostname) {
        this.hostname = this.hostname.slice(1, -1);
        if (rest[0] !== '/') {
          rest = '/' + rest;
        }
      }
    }

    // Now rest is set to the post-host stuff.
    // Chop off any delim chars.
    if (!unsafeProtocol.has(lowerProto)) {
      // First, make 100% sure that any "autoEscape" chars get
      // escaped, even if encodeURIComponent doesn't think they
      // need to be.
      rest = autoEscapeStr(rest);
    }

    let questionIdx = -1;
    let hashIdx = -1;
    for (let i = 0; i < rest.length; ++i) {
      const code = rest.charCodeAt(i);
      if (code === CHAR_HASH) {
        this.hash = rest.slice(i);
        hashIdx = i;
        break;
      } else if (code === CHAR_QUESTION_MARK && questionIdx === -1) {
        questionIdx = i;
      }
    }

    if (questionIdx !== -1) {
      if (hashIdx === -1) {
        this.search = rest.slice(questionIdx);
        this.query = rest.slice(questionIdx + 1);
      } else {
        this.search = rest.slice(questionIdx, hashIdx);
        this.query = rest.slice(questionIdx + 1, hashIdx);
      }
      if (parseQueryString) {
        this.query = modules['node:querystring'].parse(this.query);
      }
    } else if (parseQueryString) {
      // No query string, but parseQueryString still requested
      this.search = null;
      this.query = Object.create(null);
    }

    const useQuestionIdx =
      questionIdx !== -1 && (hashIdx === -1 || questionIdx < hashIdx);
    const firstIdx = useQuestionIdx ? questionIdx : hashIdx;
    if (firstIdx === -1) {
      if (rest.length > 0)
        this.pathname = rest;
    } else if (firstIdx > 0) {
      this.pathname = rest.slice(0, firstIdx);
    }
    if (slashedProtocol.has(lowerProto) &&
        this.hostname && !this.pathname) {
      this.pathname = '/';
    }

    // To support http.request
    if (this.pathname || this.search) {
      const p = this.pathname || '';
      const s = this.search || '';
      this.path = p + s;
    }

    // Finally, reconstruct the href based on what has been validated.
    this.href = this.format();
    return this;
  };

  function getHostname(self, rest, hostname, url) {
    for (let i = 0; i < hostname.length; ++i) {
      const code = hostname.charCodeAt(i);
      const isValid = (code !== CHAR_FORWARD_SLASH &&
                       code !== CHAR_BACKWARD_SLASH &&
                       code !== CHAR_HASH &&
                       code !== CHAR_QUESTION_MARK &&
                       code !== CHAR_COLON);

      if (!isValid) {
        // If leftover starts with :, then it represents an invalid port.
        if (code === CHAR_COLON) {
          throw Object.assign(new TypeError("Invalid port in url " + url),{code:"ERR_INVALID_ARG_VALUE"});
        }
        self.hostname = hostname.slice(0, i);
        return `/${hostname.slice(i)}${rest}`;
      }
    }
    return rest;
  }

  const escapedCodes = [
    /* 0 - 9 */ '', '', '', '', '', '', '', '', '', '%09',
    /* 10 - 19 */ '%0A', '', '', '%0D', '', '', '', '', '', '',
    /* 20 - 29 */ '', '', '', '', '', '', '', '', '', '',
    /* 30 - 39 */ '', '', '%20', '', '%22', '', '', '', '', '%27',
    /* 40 - 49 */ '', '', '', '', '', '', '', '', '', '',
    /* 50 - 59 */ '', '', '', '', '', '', '', '', '', '',
    /* 60 - 69 */ '%3C', '', '%3E', '', '', '', '', '', '', '',
    /* 70 - 79 */ '', '', '', '', '', '', '', '', '', '',
    /* 80 - 89 */ '', '', '', '', '', '', '', '', '', '',
    /* 90 - 99 */ '', '', '%5C', '', '%5E', '', '%60', '', '', '',
    /* 100 - 109 */ '', '', '', '', '', '', '', '', '', '',
    /* 110 - 119 */ '', '', '', '', '', '', '', '', '', '',
    /* 120 - 125 */ '', '', '', '%7B', '%7C', '%7D',
  ];

  // Automatically escape all delimiters and unwise characters from RFC 2396.
  // Also escape single quotes in case of an XSS attack.
  // Return the escaped string.
  function autoEscapeStr(rest) {
    let escaped = '';
    let lastEscapedPos = 0;
    for (let i = 0; i < rest.length; ++i) {
      // `escaped` contains substring up to the last escaped character.
      const escapedChar = escapedCodes[rest.charCodeAt(i)];
      if (escapedChar) {
        // Concat if there are ordinary characters in the middle.
        if (i > lastEscapedPos)
          escaped += rest.slice(lastEscapedPos, i);
        escaped += escapedChar;
        lastEscapedPos = i + 1;
      }
    }
    if (lastEscapedPos === 0)  // Nothing has been escaped.
      return rest;

    // There are ordinary characters at the end.
    if (lastEscapedPos < rest.length)
      escaped += rest.slice(lastEscapedPos);

    return escaped;
  }

  Url.prototype.format = function format() {
    let auth = this.auth || '';
    if (auth) {
      auth = encodeURIComponent(auth).replace(/%3A/g, ':');
      auth += '@';
    }

    let protocol = this.protocol || '';
    if (protocol && StringPrototypeCharCodeAt(protocol, protocol.length - 1) !== 58 /* : */) {
      protocol += ':';
    }

    let pathname = this.pathname || '';
    let hash = this.hash || '';
    let host = '';
    let query = '';

    if (this.host) {
      host = auth + this.host;
    } else if (this.hostname) {
      host = auth + (
        StringPrototypeIndexOf(this.hostname, ':') !== -1 && !isIpv6Hostname(this.hostname) ?
          '[' + this.hostname + ']' :
          this.hostname
      );
      if (this.port) {
        host += ':' + this.port;
      }
    }

    if (this.query !== null && typeof this.query === 'object') {
      query = modules['node:querystring'].stringify(this.query);
    }
    let search = this.search || (query && ('?' + query)) || '';

    if (StringPrototypeIndexOf(pathname, '#') !== -1 || StringPrototypeIndexOf(pathname, '?') !== -1) {
      let newPathname = '';
      let lastPos = 0;
      const len = pathname.length;
      for (let i = 0; i < len; i++) {
        const code = StringPrototypeCharCodeAt(pathname, i);
        if (code === CHAR_HASH || code === CHAR_QUESTION_MARK) {
          if (i > lastPos) {
            newPathname += StringPrototypeSlice(pathname, lastPos, i);
          }
          newPathname += (code === CHAR_HASH ? '%23' : '%3F');
          lastPos = i + 1;
        }
      }
      if (lastPos < len) {
        newPathname += StringPrototypeSlice(pathname, lastPos);
      }
      pathname = newPathname;
    }

    // Only the slashedProtocols get the //.  Not mailto:, xmpp:, etc.
    // unless they had them to begin with.
    if (this.slashes || slashedProtocol.has(protocol)) {
      if (this.slashes || host) {
        if (pathname && StringPrototypeCharCodeAt(pathname, 0) !== CHAR_FORWARD_SLASH)
          pathname = '/' + pathname;
        host = '//' + host;
      } else if (protocol.length >= 4 &&
                 StringPrototypeCharCodeAt(protocol, 0) === 102/* f */ &&
                 StringPrototypeCharCodeAt(protocol, 1) === 105/* i */ &&
                 StringPrototypeCharCodeAt(protocol, 2) === 108/* l */ &&
                 StringPrototypeCharCodeAt(protocol, 3) === 101/* e */) {
        host = '//';
      }
    }

    // Escape '#' in search.
    if (StringPrototypeIndexOf(search, '#') !== -1) {
      search = StringPrototypeReplaceAll(search, '#', '%23');
    }

    if (hash && StringPrototypeCharCodeAt(hash, 0) !== CHAR_HASH) {
      hash = '#' + hash;
    }
    if (search && StringPrototypeCharCodeAt(search, 0) !== CHAR_QUESTION_MARK) {
      search = '?' + search;
    }

    return protocol + host + pathname + search + hash;
  };

  function resolveUrl(source, relative) {
    return parseUrl(source, false, true).resolve(relative);
  }

  Url.prototype.resolve = function resolve(relative) {
    return this.resolveObject(parseUrl(relative, false, true)).format();
  };

  function resolveObject(source, relative) {
    if (!source) return relative;
    return parseUrl(source, false, true).resolveObject(relative);
  }

  Url.prototype.resolveObject = function resolveObject(relative) {
    if (typeof relative === 'string') {
      const rel = new Url();
      rel.parse(relative, false, true);
      relative = rel;
    }

    const result = new Url();
    ObjectAssign(result, this);

    // Hash is always overridden, no matter what.
    // even href="" will remove it.
    result.hash = relative.hash;

    // If the relative url is empty, then there's nothing left to do here.
    if (relative.href === '') {
      result.href = result.format();
      return result;
    }

    // Hrefs like //foo/bar always cut to the protocol.
    if (relative.slashes && !relative.protocol) {
      // Take everything except the protocol from relative
      const relativeWithoutProtocol = ObjectKeys(relative).reduce((acc, key) => {
        if (key !== 'protocol') {
          acc[key] = relative[key];
        }
        return acc;
      }, {});
      ObjectAssign(result, relativeWithoutProtocol);

      // parseUrl appends trailing / to urls like http://www.example.com
      if (slashedProtocol.has(result.protocol) &&
          result.hostname && !result.pathname) {
        result.path = result.pathname = '/';
      }

      result.href = result.format();
      return result;
    }

    if (relative.protocol && relative.protocol !== result.protocol) {
      // If it's a known url protocol, then changing
      // the protocol does weird things
      // first, if it's not file:, then we MUST have a host,
      // and if there was a path
      // to begin with, then we MUST have a path.
      // if it is file:, then the host is dropped,
      // because that's known to be hostless.
      // anything else is assumed to be absolute.
      if (!slashedProtocol.has(relative.protocol)) {
        ObjectAssign(result, relative);
        result.href = result.format();
        return result;
      }

      result.protocol = relative.protocol;
      if (!relative.host &&
          !/^file:?$/.test(relative.protocol) &&
          !hostlessProtocol.has(relative.protocol)) {
        const relPath = (relative.pathname || '').split('/');
        while (relPath.length && !(relative.host = relPath.shift()));
        relative.host ||= '';
        relative.hostname ||= '';
        if (relPath[0] !== '') relPath.unshift('');
        if (relPath.length < 2) relPath.unshift('');
        result.pathname = relPath.join('/');
      } else {
        result.pathname = relative.pathname;
      }
      result.search = relative.search;
      result.query = relative.query;
      result.host = relative.host || '';
      result.auth = relative.auth;
      result.hostname = relative.hostname || relative.host;
      result.port = relative.port;
      // To support http.request
      if (result.pathname || result.search) {
        const p = result.pathname || '';
        const s = result.search || '';
        result.path = p + s;
      }
      result.slashes ||= relative.slashes;
      result.href = result.format();
      return result;
    }

    const isSourceAbs = (result.pathname && result.pathname.charAt(0) === '/');
    const isRelAbs = (
      relative.host || (relative.pathname && relative.pathname.charAt(0) === '/')
    );
    let mustEndAbs = (isRelAbs || isSourceAbs ||
                      (result.host && relative.pathname));
    const removeAllDots = mustEndAbs;
    let srcPath = (result.pathname && result.pathname.split('/')) || [];
    const relPath = (relative.pathname && relative.pathname.split('/')) || [];
    const noLeadingSlashes = result.protocol &&
        !slashedProtocol.has(result.protocol);

    // If the url is a non-slashed url, then relative
    // links like ../.. should be able
    // to crawl up to the hostname, as well.  This is strange.
    // result.protocol has already been set by now.
    // Later on, put the first path part into the host field.
    if (noLeadingSlashes) {
      result.hostname = '';
      result.port = null;
      if (result.host) {
        if (srcPath[0] === '') srcPath[0] = result.host;
        else srcPath.unshift(result.host);
      }
      result.host = '';
      if (relative.protocol) {
        relative.hostname = null;
        relative.port = null;
        result.auth = null;
        if (relative.host) {
          if (relPath[0] === '') relPath[0] = relative.host;
          else relPath.unshift(relative.host);
        }
        relative.host = null;
      }
      mustEndAbs &&= (relPath[0] === '' || srcPath[0] === '');
    }

    if (isRelAbs) {
      // it's absolute.
      if (relative.host || relative.host === '') {
        if (result.host !== relative.host) result.auth = null;
        result.host = relative.host;
        result.port = relative.port;
      }
      if (relative.hostname || relative.hostname === '') {
        if (result.hostname !== relative.hostname) result.auth = null;
        result.hostname = relative.hostname;
      }
      result.search = relative.search;
      result.query = relative.query;
      srcPath = relPath;
      // Fall through to the dot-handling below.
    } else if (relPath.length) {
      // it's relative
      // throw away the existing file, and take the new path instead.
      srcPath ||= [];
      srcPath.pop();
      srcPath = srcPath.concat(relPath);
      result.search = relative.search;
      result.query = relative.query;
    } else if (relative.search !== null && relative.search !== undefined) {
      // Just pull out the search.
      // like href='?foo'.
      // Put this after the other two cases because it simplifies the booleans
      if (noLeadingSlashes) {
        result.hostname = result.host = srcPath.shift();
        // Occasionally the auth can get stuck only in host.
        // This especially happens in cases like
        // url.resolveObject('mailto:local1@domain1', 'local2@domain2')
        const authInHost =
          result.host && result.host.indexOf('@') > 0 && result.host.split('@');
        if (authInHost) {
          result.auth = authInHost.shift();
          result.host = result.hostname = authInHost.shift();
        }
      }
      result.search = relative.search;
      result.query = relative.query;
      // To support http.request
      if (result.pathname !== null || result.search !== null) {
        result.path = (result.pathname ? result.pathname : '') +
                      (result.search ? result.search : '');
      }
      result.href = result.format();
      return result;
    }

    if (!srcPath.length) {
      // No path at all. All other things were already handled above.
      result.pathname = null;
      // To support http.request
      if (result.search) {
        result.path = '/' + result.search;
      } else {
        result.path = null;
      }
      result.href = result.format();
      return result;
    }

    // If a url ENDs in . or .., then it must get a trailing slash.
    // however, if it ends in anything else non-slashy,
    // then it must NOT get a trailing slash.
    let last = srcPath[srcPath.length - 1];
    const hasTrailingSlash = (
      ((result.host || relative.host || srcPath.length > 1) &&
      (last === '.' || last === '..')) || last === '');

    // Strip single dots, resolve double dots to parent dir
    // if the path tries to go above the root, `up` ends up > 0
    let up = 0;
    for (let i = srcPath.length - 1; i >= 0; i--) {
      last = srcPath[i];
      if (last === '.') {
        srcPath.splice(i, 1);
      } else if (last === '..') {
        srcPath.splice(i, 1);
        up++;
      } else if (up) {
        srcPath.splice(i, 1);
        up--;
      }
    }

    // If the path is allowed to go above the root, restore leading ..s
    if (!mustEndAbs && !removeAllDots) {
      while (up--) {
        srcPath.unshift('..');
      }
    }

    if (mustEndAbs && srcPath[0] !== '' &&
        (!srcPath[0] || srcPath[0].charAt(0) !== '/')) {
      srcPath.unshift('');
    }

    if (hasTrailingSlash && StringPrototypeAt(ArrayPrototypeJoin(srcPath, '/'), -1) !== '/') {
      srcPath.push('');
    }

    const isAbsolute = srcPath[0] === '' ||
        (srcPath[0] && srcPath[0].charAt(0) === '/');

    // put the host back
    if (noLeadingSlashes) {
      result.hostname =
        result.host = isAbsolute ? '' : srcPath.length ? srcPath.shift() : '';
      // Occasionally the auth can get stuck only in host.
      // This especially happens in cases like
      // url.resolveObject('mailto:local1@domain1', 'local2@domain2')
      const authInHost = result.host && result.host.indexOf('@') > 0 ?
        result.host.split('@') : false;
      if (authInHost) {
        result.auth = authInHost.shift();
        result.host = result.hostname = authInHost.shift();
      }
    }

    mustEndAbs ||= (result.host && srcPath.length);

    if (mustEndAbs && !isAbsolute) {
      srcPath.unshift('');
    }

    if (!srcPath.length) {
      result.pathname = null;
      result.path = null;
    } else {
      result.pathname = srcPath.join('/');
    }

    // To support request.http
    if (result.pathname !== null || result.search !== null) {
      result.path = (result.pathname ? result.pathname : '') +
                    (result.search ? result.search : '');
    }
    result.auth = relative.auth || result.auth;
    result.slashes ||= relative.slashes;
    result.href = result.format();
    return result;
  };

  Url.prototype.parseHost = function parseHost() {
    let host = this.host;
    let port = portPattern.exec(host);
    if (port) {
      port = port[0];
      if (port !== ':') {
        this.port = port.slice(1);
      }
      host = host.slice(0, host.length - port.length);
    }
    if (host) this.hostname = host;
  };

  modules["node:url"] = {
    URL, URLSearchParams, fileURLToPath, fileURLToPathBuffer, pathToFileURL, domainToASCII, domainToUnicode,
    Url, parse:parseUrl, format:formatUrl, resolve:resolveUrl, urlToHttpOptions,
    resolveObject,
  };
  ctx.parseURL = parseURL;
  ctx.fileURLToPath = fileURLToPath;
  // @ref LLP 0019.003#6-source-loader — virtual graph IDs have no Windows drive.
  ctx.graphURL = path => pathToFileURL(path, path.startsWith("/__ibex_hooks/") ? {windows:false} : undefined).href;
  ctx.graphFile = url => url.startsWith("file:///__ibex_node/") || url.startsWith("file:///__ibex_hooks/")
    ? fileURLToPath(url,{windows:false}) : fileURLToPath(url);
  ctx.pathToFileURL = pathToFileURL;
  if (proc.argv[1]) globalThis.__ibex_main_url = pathToFileURL(proc.argv[1]).href;
  return files;
}
