// @ref LLP 0019.003#3-built-in-identity-and-discovery — keep Node's
// terminal conventions separate from the VM's bounded object inspector.
export function init(host, handle) {
  const ctx = handle._ctx;
  const processEnv = ctx.proc.env;
  const defaults = Object.seal({
    showHidden:false, depth:2, colors:false, customInspect:true, showProxy:false,
    maxArrayLength:100, maxStringLength:10000, breakLength:80, compact:3,
    sorted:false, getters:false, numericSeparator:false,
  });
  function checkOptions(options) {
    if (!options || typeof options !== "object" || Array.isArray(options))
      throw ctx.argumentTypeError("options", "object", options);
  }

  function stripVTControlCharacters(str) {
    if (typeof str !== "string") throw ctx.argumentTypeError("str", "string", str);
    // OSC titles and hyperlink targets end with BEL or a string terminator.
    // The visible label lives between the opening and closing OSC records.
    return str.replace(/\x1b\][^\x07\x1b\x9c]*(?:\x07|\x1b\\|\x9c)/g, "")
      .replace(/(?:\x1b\[?|\x9b)[?=>!#()]*[0-9;]*(?:[A-PR-TZcf-nt-u=><~]|[0-9])/g, "");
  }

  // SGR codes are public as inspect.colors. Keep aliases non-enumerable
  // and resolve them on access so a caller can replace a color pair.
  function palette() {
    const table = Object.assign(Object.create(null), {
      reset:[0,0], bold:[1,22], dim:[2,22], italic:[3,23], underline:[4,24],
      blink:[5,25], inverse:[7,27], hidden:[8,28], strikethrough:[9,29], doubleunderline:[21,24],
    });
    const names = ["black","red","green","yellow","blue","magenta","cyan","white"];
    for (const base of [30,40,90,100]) {
      if (base === 90) {
        table.framed = [51,54];
        table.overlined = [53,55];
      }
      const background = base === 40 || base === 100;
      names.forEach((color,i) => {
        let name = base < 90 ? color : i === 0 ? "gray" : color + "Bright";
        if (background) name = "bg" + name[0].toUpperCase() + name.slice(1);
        table[name] = [base+i, background ? 49 : 39];
      });
    }
    const aliases = {
      grey:"gray", blackBright:"gray", bgGrey:"bgGray", bgBlackBright:"bgGray",
      faint:"dim", crossedout:"strikethrough", strikeThrough:"strikethrough",
      crossedOut:"strikethrough", conceal:"hidden", swapColors:"inverse",
      swapcolors:"inverse", doubleUnderline:"doubleunderline",
    };
    for (const [alias, name] of Object.entries(aliases)) {
      Object.defineProperty(table, alias, {
        configurable:true, get() { return this[name]; }, set(value) { this[name] = value; }
      });
    }
    return table;
  }
  const sgr = code => "\x1b[" + code + "m";
  function stylePair(name) {
    if (name === "none") return;
    if (typeof name === "string" && Object.hasOwn(utilInspect.colors,name))
      return utilInspect.colors[name];
    let reason;
    if (typeof name === "string" && name[0] === "#") {
      if (/^#(?:[a-fA-F0-9]{3}|[a-fA-F0-9]{6})$/.test(name)) {
        let hex = name.slice(1);
        if (hex.length === 3) hex = hex.replace(/./g, "$&$&");
        const rgb = parseInt(hex,16);
        return ["38;2;" + (rgb >> 16) + ";" + ((rgb >> 8) & 255) + ";" + (rgb & 255), 39];
      }
      reason = "a valid hex color (#RGB or #RRGGBB)";
    } else {
      reason = "one of: '" + Object.getOwnPropertyNames(utilInspect.colors).join("', '") + "'";
    }
    throw Object.assign(new TypeError("The argument 'format' must be " + reason +
      ". Received " + utilInspect(name)), {code:"ERR_INVALID_ARG_VALUE"});
  }
  function styleEnabled(stream) {
    const env = ctx.proc.env;
    if (env.FORCE_COLOR !== undefined) return ctx.colorDepth(env) > 1;
    return !!stream.isTTY && (!stream.getColorDepth || stream.getColorDepth() > 1);
  }
  function styleText(format, text, options = {}) {
    checkOptions(options);
    if (typeof text !== "string") throw ctx.argumentTypeError("text","string",text);
    const {validateStream = true} = options;
    if (typeof validateStream !== "boolean")
      throw ctx.argumentTypeError("options.validateStream","boolean",validateStream);
    let enabled = true;
    if (validateStream) {
      const stream = options.stream ?? ctx.proc.stdout;
      if (stream !== ctx.proc.stdout && stream !== ctx.proc.stderr && stream !== ctx.proc.stdin &&
          !(stream instanceof ctx.modules["node:stream"].Stream) &&
          !(typeof ReadableStream === "function" && stream instanceof ReadableStream) &&
          !(typeof WritableStream === "function" && stream instanceof WritableStream))
        throw ctx.argumentTypeError("stream","an instance of ReadableStream, WritableStream, or Stream",stream);
      enabled = styleEnabled(stream);
    }
    let prefix = "", suffix = "";
    for (const name of Array.isArray(format) ? format : [format]) {
      const pair = stylePair(name);
      if (!enabled || !pair) continue;
      const open = sgr(pair[0]), close = sgr(pair[1]);
      prefix += open;
      suffix = close + suffix;
      // A nested reset of bold or dim clears both. Keep the reset
      // before restoring the outer intensity. Leave trailing resets alone.
      if (text.includes(close)) {
        const restore = pair[1] === 22 ? close + open : open;
        const end = text.endsWith(close) ? close : "";
        const body = end ? text.slice(0,-end.length) : text;
        text = body.split(close).join(restore) + end;
      }
    }
    return prefix + text + suffix;
  }
  const errorProto = Error.prototype;
  const stacks = ctx.formattedStacks = new WeakMap();
  // @ref LLP 0019.003#3-built-in-identity-and-discovery — packages also
  // construct errors by inheriting Error.prototype and capturing a stack.
  // Never force a lazy formatter or call a user getter during inspection.
  function errorText(value, text) {
    if (value === null || typeof value !== "object" || host.isProxy(value)) return text;
    const desc = Object.getOwnPropertyDescriptor(value,"message");
    if (typeof desc?.value !== "string" || desc.enumerable) return text;
    let name;
    for (let obj = value, i = 0; obj && i < 32; obj = Object.getPrototypeOf(obj), i++) {
      if (host.isProxy(obj)) break;
      name ??= Object.getOwnPropertyDescriptor(obj,"name");
      if (obj !== errorProto) continue;
      const stack = Object.getOwnPropertyDescriptor(value,"stack");
      const cached = stack?.value ?? stacks.get(stack?.get);
      const label = typeof name?.value === "string" ? name.value : "Error";
      const title = typeof cached === "string" ? cached : label + (desc.value ? ": " + desc.value : "");
      const fields = text.indexOf("{");
      const suffix = fields < 0 || text.endsWith("{}") ? "" : " " + text.slice(fields);
      return (title + suffix).slice(0,32768);
    }
    return text;
  }
  const customInspect = Symbol.for("nodejs.util.inspect.custom");
  const errorFormatter = Object.getOwnPropertyDescriptor(errorProto,customInspect)?.get;
  function inspectHook(value) {
    const hook = host.inspectHook(value,customInspect);
    if (hook !== undefined || !errorFormatter || !host.isNativeError(value)) return hook;
    // Only the preinstalled getter may run. A shadowing property, even
    // one set to undefined, suppresses the inherited formatter.
    for (let obj = value, i = 0; obj && i < 32; i++, obj = Object.getPrototypeOf(obj)) {
      if (host.isProxy(obj)) return;
      if (obj === errorProto) return errorFormatter();
      if (Object.hasOwn(obj,customInspect)) return;
    }
  }
  function utilInspect(val, opts, depth, colors) {
    if (opts && typeof opts === "object") {
      depth = opts.depth;
      colors = opts.colors;
    }
    if (depth === undefined) depth = defaults.depth;
    if (colors === undefined) colors = defaults.colors;
    const items = opts?.maxArrayLength === undefined ? defaults.maxArrayLength : opts.maxArrayLength;
    const length = opts?.maxStringLength === undefined ? defaults.maxStringLength : opts.maxStringLength;
    if (typeof val === "number" || typeof val === "bigint") {
      const text = numeric(val, opts?.numericSeparator ?? defaults.numericSeparator);
      return colors ? stylize(text, typeof val) : text;
    }
    if (host.inspectHook && (opts?.customInspect ?? defaults.customInspect) && val != null &&
        (typeof val === "object" || typeof val === "function")) {
      const fn = inspectHook(val);
      if (typeof fn === "function" && fn !== utilInspect) {
        const result = Reflect.apply(fn,val,[depth,
          {...defaults,depth,colors:!!colors,stylize:colors ? stylize : String,...opts},utilInspect]);
        if (typeof result === "string") return result;
        val = result;
      }
    }
    // @ref LLP 0019.003#45-worker-threads — only snapshot the original
    // host-owned environment. Arbitrary proxies must stay opaque.
    if (ctx.standalone && val === processEnv) val = {...processEnv};
    let text = host.inspect(val, depth === null ? Infinity : (depth ?? 2) + 1, !!colors,
      items === null ? Infinity : items, length === null ? Infinity : length,
      opts?.breakLength ?? defaults.breakLength, !!(opts?.numericSeparator ?? defaults.numericSeparator));
    text = errorText(val,text);
    return colors ? text.replace(/\x1b\[(\d+)m([^\x1b]*)\x1b\[0m/g,
      (_,code,s)=>"\x1b["+code+"m"+s+"\x1b["+(code==="1"?"22":"39")+"m") : text;
  }
  utilInspect.custom = customInspect;
  Object.defineProperty(utilInspect,"defaultOptions",{
    get() { return defaults; },
    set(options) { checkOptions(options); Object.assign(defaults,options); }
  });
  utilInspect.colors = palette();
  utilInspect.styles = Object.assign(Object.create(null), {
    special:"cyan", number:"yellow", bigint:"yellow", boolean:"yellow", undefined:"grey",
    null:"bold", string:"green", symbol:"green", date:"magenta", module:"underline",
  });
  function stylize(text, type) {
    const style = utilInspect.styles[type];
    if (typeof style === "function") return style(text);
    const pair = utilInspect.colors[style];
    return pair ? sgr(pair[0]) + text + sgr(pair[1]) : text;
  }
  function numeric(value, separate) {
    if (Object.is(value,-0)) return "-0";
    if (separate) return host.inspect(value, 0, false, 0, 0, 0, true);
    return typeof value === "bigint" ? String(value) + "n" : String(value);
  }
  // %s deliberately allows user conversion. Keep this path separate
  // from inspect(), which must never call an ordinary toString getter.
  const inspectPrototypes = new Set([Object.prototype, Array.prototype, Date.prototype,
    RegExp.prototype, Error.prototype, Number.prototype, String.prototype,
    Boolean.prototype, Symbol.prototype, BigInt.prototype]);
  function hasConversion(value, key) {
    for (let p = value, i = 0; p && i < 64; p = Object.getPrototypeOf(p), i++) {
      if (host.isProxy?.(p)) return false;
      if (Object.hasOwn(p,key)) return !inspectPrototypes.has(p) && typeof value[key] === "function";
    }
    return false;
  }
  function utilFormat(...args) {
    return formatWithOptions({}, ...args);
  }
  function formatWithOptions(opts, ...args) {
    if (opts === null || typeof opts !== "object" || Array.isArray(opts)) {
      const err = new TypeError('The "inspectOptions" argument must be an object');
      err.code = "ERR_INVALID_ARG_TYPE";
      throw err;
    }
    if (args.length === 0) return "";
    let i = 0;
    const separate = opts.numericSeparator ?? defaults.numericSeparator;
    const parts = [];
    if (typeof args[0] === "string") {
      const first = args[i++];
      if (args.length === 1) return first;
      parts.push(first.replace(/%[sdifjoOc%]/g, token => {
        if (token === "%%") return "%";
        if (i >= args.length) return token;
        const v = args[i++];
        if (token === "%c") return "";
        if (token === "%j") {
          try { return String(JSON.stringify(v)); }
          catch (err) {
            if (err instanceof TypeError && /circular|cyclic/i.test(err.message)) return "[Circular]";
            throw err;
          }
        }
        if (token === "%o") return utilInspect(v, { ...opts, depth: 4 });
        if (token === "%O") return utilInspect(v, opts);
        if (token === "%s") {
          if (v !== null && typeof v === "object") {
            if (hasConversion(v, Symbol.toPrimitive) || hasConversion(v, "toString")) return String(v);
            return utilInspect(v, { ...opts, colors: false, depth: 0 });
          }
          if (typeof v === "number" || typeof v === "bigint") return numeric(v,separate);
          return String(v);
        }
        if (typeof v === "symbol") return "NaN";
        if (typeof v === "bigint" && token !== "%f") return numeric(v,separate);
        const n = token === "%d" ? Number(v) : token === "%i" ? parseInt(v) : parseFloat(v);
        return numeric(n,separate);
      }));
    }
    for (; i < args.length; i++) {
      parts.push(typeof args[i] === "string" ? args[i] : utilInspect(args[i], opts));
    }
    return parts.join(" ");
  }
  ctx.formatters = {utilInspect, utilFormat, formatWithOptions, stripVTControlCharacters, styleText};
}
