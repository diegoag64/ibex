// @ref LLP 0019.003#51-duplex-tcp — use the host's IP parser for rules,
// socket addresses and connections. Store mapped IPv4 and IPv6 in the
// same unsigned 128-bit domain for exact range and prefix comparisons.
export function init(host, handle) {
  const {URL} = globalThis;
  const ctx = handle._ctx;
  const net = ctx.modules["node:net"];
  const addresses = new WeakMap(), lists = new WeakMap();
  const inspect = Symbol.for("nodejs.util.inspect.custom");
  function invalid(Type, code, message) {
    const err = new Type(message);
    err.code = code;
    err.toString = function() { return this.name + " [" + this.code + "]: " + this.message; };
    throw err;
  }
  function type(name, expected) {
    invalid(TypeError, "ERR_INVALID_ARG_TYPE", 'The "' + name + '" argument must be of type ' + expected);
  }
  function integer(name, n, max) {
    if (typeof n !== "number") type(name, "number");
    if (!Number.isInteger(n) || n < 0 || n > max)
      invalid(RangeError, "ERR_OUT_OF_RANGE", 'The value of "' + name + '" is out of range. It must be >= 0 && <= ' + max);
  }
  function familyName(family) {
    const lower = typeof family === "string" && family.toLowerCase();
    if (lower !== "ipv4" && lower !== "ipv6")
      invalid(TypeError, "ERR_INVALID_ARG_VALUE", "Invalid options.family");
    return lower;
  }
  function parse(address, family, check) {
    const result = host.ipFamily(address, true);
    if (!result || (result[0].includes(":") ? "ipv6" : "ipv4") !== family) {
      if (check) return null;
      invalid(Error, "ERR_INVALID_ADDRESS", "Invalid socket address");
    }
    return {address:result[0], family, bits:BigInt(result[1])};
  }

  class SocketAddress {
    constructor(options = {}) {
      if (!options || typeof options !== "object" || Array.isArray(options)) type("options", "object");
      const {family = "ipv4", port = 0, flowlabel = 0} = options;
      const kind = familyName(family);
      const {address = kind === "ipv4" ? "127.0.0.1" : "::"} = options;
      if (typeof address !== "string") type("options.address", "string");
      if ((typeof port !== "string" && typeof port !== "number") || !String(port).trim() ||
          !Number.isInteger(+port) || +port < 0 || +port > 65535)
        invalid(RangeError, "ERR_SOCKET_BAD_PORT", "Invalid socket address port");
      integer("flowlabel", flowlabel, kind === "ipv6" ? 0xfffff : 0xffffffff);
      const data = parse(address, kind);
      data.port = +port || 0;
      data.flowlabel = kind === "ipv6" ? flowlabel || 0 : 0;
      addresses.set(this, data);
    }
    static isSocketAddress(value) { return addresses.has(value); }
    static parse(input) {
      if (typeof input !== "string") type("input", "string");
      let url;
      try { url = new URL("http://" + input); } catch { return; }
      const ipv6 = url.hostname.startsWith("[");
      const address = ipv6 ? url.hostname.slice(1, -1) : url.hostname;
      if (net.isIP(address)) return new SocketAddress({
        address, port:Number(url.port), family:ipv6 ? "ipv6" : "ipv4",
      });
    }
    get address() { return addresses.get(this).address; }
    get family() { return addresses.get(this).family; }
    get flowlabel() { return addresses.get(this).flowlabel; }
    get port() { return addresses.get(this).port; }
    toJSON() {
      const {address, port, family, flowlabel} = addresses.get(this);
      return {address, port, family, flowlabel};
    }
    [inspect](depth, opts, format) {
      return depth < 0 ? "[SocketAddress]" : "SocketAddress " + format(this.toJSON(), opts);
    }
  }

  function endpoint(address, family = "ipv4", check = false) {
    if (addresses.has(address)) return addresses.get(address);
    if (typeof address !== "string") type("address", "string");
    if (typeof family !== "string") type("family", "string");
    if (check && !/^ipv[46]$/i.test(family)) return null;
    return parse(address, familyName(family), check);
  }
  function rule(kind, start, suffix, min, max) {
    const version = start.family === "ipv4" ? "IPv4" : "IPv6";
    return {text:kind + ": " + version + " " + start.address + suffix, min, max};
  }
  function single(start) { return rule("Address", start, "", start.bits, start.bits); }
  function range(start, end) {
    if (start.bits > end.bits)
      invalid(TypeError, "ERR_INVALID_ARG_VALUE", "The end of the range must come after the start");
    return rule("Range", start, "-" + end.address, start.bits, end.bits);
  }
  function subnet(start, prefix) {
    const width = start.family === "ipv4" ? 32 : 128;
    integer("prefix", prefix, width);
    const hostBits = BigInt(width - prefix);
    const min = (start.bits >> hostBits) << hostBits;
    return rule("Subnet", start, "/" + prefix, min, min + (1n << hostBits) - 1n);
  }
  function readRule(text) {
    const match = /^(Address|Range|Subnet): (IPv[46]) (\S+)$/.exec(text);
    if (!match) return;
    const [, kind, family, value] = match;
    if (kind === "Address") return single(endpoint(value, family));
    if (kind === "Range") {
      const [from,to] = value.split("-");
      return range(endpoint(from,family), endpoint(to,family));
    }
    const [address, prefix] = value.split("/");
    return subnet(endpoint(address,family), Number(prefix));
  }

  // Only a list sent through a worker channel needs shared storage.
  // Keep the parsed rules local and fetch additions in publication order.
  function update(list, added) {
    const state = lists.get(list);
    const {entries, key} = state;
    if (key) {
      const pending = ctx.sharedRules(key, entries.length, added?.text);
      for (const text of pending) entries.push(readRule(text));
    } else if (added) entries.push(added);
    return entries;
  }
  class BlockList {
    constructor() { lists.set(this, {entries:[]}); }
    static isBlockList(value) { return lists.has(value); }
    addAddress(address, family) { update(this, single(endpoint(address, family))); }
    addRange(start, end, family) {
      update(this, range(endpoint(start, family), endpoint(end, family)));
    }
    addSubnet(address, prefix, family) { update(this, subnet(endpoint(address,family), prefix)); }
    check(address, family) {
      const ip = endpoint(address, family, true);
      if (!ip) return false;
      return update(this).some(entry => ip.bits >= entry.min && ip.bits <= entry.max);
    }
    get rules() { return update(this).map(entry => entry.text).reverse(); }
    toJSON() { return this.rules; }
    fromJSON(value) {
      const rules = typeof value === "string" ? JSON.parse(value) : value;
      if (!Array.isArray(rules) || rules.some(item => typeof item !== "string"))
        type("rules", "an array of strings");
      for (const text of rules) {
        const entry = readRule(text);
        if (entry) update(this, entry);
      }
    }
    [inspect](depth, opts, format) {
      return depth < 0 ? "[BlockList]" : "BlockList " + format({rules:this.rules}, opts);
    }
  }
  Object.assign(net, {SocketAddress, BlockList});
  // @ref LLP 0019.003#45-worker-threads — local clones can share the
  // backing record directly. Worker packets carry a private identity.
  ctx.netClone = {
    addresses, lists,
    exportList(list, local) {
      const state = lists.get(list);
      if (local) return state;
      // A standalone stub without shared memory can still send a snapshot
      // of the rule strings. The source host shares subsequent additions.
      if (!ctx.sharedRules) return JSON.stringify(state.entries.map(entry => entry.text));
      if (!state.key) {
        const key = new SharedArrayBuffer(1);
        ctx.sharedRules(key, 0, state.entries.map(entry => entry.text));
        state.key = key;
      }
      return state.key;
    },
    importList(state) {
      const list = new BlockList();
      if (typeof state === "string") list.fromJSON(state);
      else lists.set(list, Object.hasOwn(state, "entries") ? state : {key:state, entries:[]});
      return list;
    },
  };
}
