// @ref LLP 0019.003#63-script-contexts — both VMs use this protocol. A
// reference names an object in its owning VM. Sending a proxy back to
// that VM recovers the original object, including on a nested callback.
export function init() {
  const {Array,ArrayBuffer,Date,Error,Map,Object,Proxy,Reflect,RegExp,Set,Symbol,TypeError,WeakMap} = globalThis;
  const known = new Map();
  for (const key of Object.getOwnPropertyNames(Symbol))
    if (typeof Symbol[key] === "symbol") known.set(Symbol[key],key);

  // @ref LLP 0019.003#63-script-contexts — complete names in the owning
  // realm. Only the first property on the private lexical table can use
  // a getter. Neither a proxy nor user code should run on a tab press.
  function members(value,parts,lexical,isProxy) {
    for (const key of parts) {
      if (value == null || isProxy(value)) return [];
      const d = Object.getOwnPropertyDescriptor(Object(value),key);
      value = lexical && d?.get ? d.get() : d?.value;
      lexical = false;
    }
    if (value == null || isProxy(value)) return [];
    const names = new Set();
    let obj = Object(value);
    for (let i = 0; obj && i < 32 && !isProxy(obj); i++) {
      for (const name of Object.getOwnPropertyNames(obj))
        if (!/^\d+$/.test(name)) names.add(name);
      obj = Reflect.getPrototypeOf(obj);
    }
    return [...names];
  }
  const mapEach = Map.prototype.forEach, setEach = Set.prototype.forEach;
  const time = Date.prototype.getTime;
  const regexpGetter = name => Object.getOwnPropertyDescriptor(RegExp.prototype,name)?.get;
  const source = regexpGetter("source");
  const flags = ["hasIndices","global","ignoreCase","multiline","dotAll","unicode","unicodeSets","sticky"]
    .map(regexpGetter);
  const foreign = new WeakMap();
  connect.reference = value => foreign.get(value);
  // @ref LLP 0019.003#63-script-contexts — reuse native copies only for
  // one graph traversal. A getter can start an independent nested clone.
  let copies;
  connect.walk = (visit,value) => {
    const previous = copies;
    copies = new Map();
    try { return visit(value); } finally { copies = previous; }
  };
  connect.members = members;
  return connect;
  function connect(root,inner,request,inspect,kindOf,ports) {
    const isProxy = value => kindOf(value) === -1;
    const followPrototype = !inner && root !== globalThis && !isProxy(root);
    let direct = false;
    let sandboxPrototype, fallback, visible;
    const locals = [root], ids = new Map([[root,0]]);
    const proxies = new Map(), refs = new Map();
    const copyIds = new WeakMap();
    let nextCopy = 0;
    // The guest can define read-only numeric keys on Object.prototype.
    function append(list,value) {
      if (inner && list.length in list)
        Object.defineProperty(list,list.length,{value,configurable:true,writable:true,enumerable:true});
      else list.push(value);
    }
    function encode(value) {
      if (refs.has(value)) return ["back",refs.get(value)];
      if (!inner && value === root) return ["back",0];
      const type = typeof value;
      if (type === "symbol") {
        if (known.has(value)) return ["known",known.get(value)];
        const key = Symbol.keyFor(value);
        if (key !== undefined) return ["registry",key];
      } else if (value === null || (type !== "object" && type !== "function")) {
        return ["copy",value];
      }
      const tag = kindOf(value);
      // @ref LLP 0019.003#63-script-contexts — native copies must work
      // after prototype changes. Read the slots before the codec sees
      // the value, without calling a shadowed getTime, source or flags.
      if (tag === -16 || tag === -10 ||
          (tag === 0 && (value instanceof ArrayBuffer || ArrayBuffer.isView(value)))) {
        if (inner && !copyIds.has(value)) copyIds.set(value,++nextCopy);
        const id = copyIds.get(value);
        if (tag === -16) return ["date",time.call(value),id];
        if (tag === -10) {
          let options = "";
          for (let i=0;i<flags.length;i++) if (flags[i]?.call(value)) options += "dgimsuvy"[i];
          return ["regexp",[source.call(value),options],id];
        }
        return ["copy",value,id];
      }
      if (!ids.has(value)) {
        ids.set(value,locals.length);
        append(locals,value);
      }
      // Keep a native error copy, but recover the original when the
      // caller tests it against a constructor belonging to this realm.
      if (tag === 0 && value instanceof Error) {
        const code = Object.getOwnPropertyDescriptor(value,"code")?.value;
        return ["error",ids.get(value),[value,value.name,typeof code === "string" ? code : undefined]];
      }
      if (type === "symbol") return ["symbol",ids.get(value),value.description];
      if (tag === -4) return ["box",ids.get(value),encode(kindOf(value,true))];
      // IsArray looks through proxies without calling traps, but throws
      // on revocation. The reference itself can still cross the boundary.
      let array;
      try { array = Array.isArray(value); }
      catch (err) {
        if (tag !== -1) throw err;
        return ["revoked",ids.get(value),type];
      }
      return [array ? "array" : type,ids.get(value),tag];
    }
    function decode([kind,value,description]) {
      switch (kind) {
        case "date":
        case "regexp":
        case "copy": {
          if (kind === "date") value = new Date(value);
          if (kind === "regexp") value = new RegExp(value[0],value[1]);
          if (!copies || description === undefined) return value;
          // Each context numbers its copies independently.
          if (!copies.has(copyIds)) copies.set(copyIds,new Map());
          const table = copies.get(copyIds);
          if (!table.has(description)) table.set(description,value);
          return table.get(description);
        }
        case "back": return locals[value];
        case "registry": return Symbol.for(value);
        case "known": return Symbol[value];
        case "keys": return value.map(decode);
        case "map": return new Map(value.map(([k,v]) => [decode(k),decode(v)]));
        case "set": return new Set(value.map(decode));
        case "descriptor": return descriptor(value,decode);
      }
      if (!proxies.has(value)) {
        const proxy = kind === "symbol" ? Symbol(description) :
          kind === "error" ? description[0] : kind === "box" ? Object(decode(description)) :
          makeProxy(kind,value,description);
        if (kind === "error" && description[1] !== proxy.name)
          Object.defineProperty(proxy,"name",{value:description[1],configurable:true,writable:true});
        if (kind === "error" && description[2] !== undefined) proxy.code = description[2];
        proxies.set(value,proxy);
        refs.set(proxy,value);
      }
      return proxies.get(value);
    }
    function descriptor(d,convert) {
      if (!d) return undefined;
      const result = {...d};
      for (const key of ["value","get","set"])
        if (Object.hasOwn(d,key)) result[key] = convert(d[key]);
      return result;
    }
    function dispatch([id,op,key,arg]) {
      const obj = locals[id];
      if (op === "port" && inner) return encode(ports.create(decode(key)));
      if ((op === "packet" && inner) || (op === "post" && !inner)) {
        const endpoints = new Map();
        for (const [number,ref] of key) endpoints.set(number,decode(ref));
        if (!inner) return encode(obj("packet",arg,endpoints));
        return encode(ports.receive(obj,endpoints,...arg));
      }
      if (op === "inspect" && inner) return encode(inspect(obj,...arg));
      if (op === "members" && inner) return ["keys", members(obj,key,arg,isProxy).map(encode)];
      // @ref LLP 0019.003#63-script-contexts — snapshot only this level.
      // Encode members as references so aliases and cycles survive the trip.
      if (op === "entries" && inner) {
        const entries = [];
        if (kindOf(obj) === 1) {
          mapEach.call(obj,(v,k) => append(entries,[encode(k),encode(v)]));
          return ["map",entries];
        }
        setEach.call(obj,v => append(entries,encode(v)));
        return ["set",entries];
      }
      if (op === "apply") return encode(Reflect.apply(obj,decode(key),arg.map(decode)));
      if (op === "construct") return encode(Reflect.construct(obj,arg.map(decode)));
      if (op === "keys") return ["keys",Reflect.ownKeys(obj).map(encode)];
      if (op === "extensible") return encode(Reflect.isExtensible(obj));
      if (op === "prevent") return encode(Reflect.preventExtensions(obj));
      if (op === "prototype") return encode(id === 0 ? globalPrototype() : Reflect.getPrototypeOf(obj));
      if (op === "setPrototype") {
        const p = decode(key);
        return encode(id === 0 ? setGlobalPrototype(p) : Reflect.setPrototypeOf(obj,p));
      }
      const k = decode(key);
      switch (op) {
        case "get": return encode(Reflect.get(obj,k,receiver(obj,arg)));
        case "set": return encode(Reflect.set(obj,k,decode(arg[0]),receiver(obj,arg[1])));
        case "has": return encode(Reflect.has(obj,k));
        case "delete": return encode(Reflect.deleteProperty(obj,k));
        case "describe": return ["descriptor",descriptor(Reflect.getOwnPropertyDescriptor(obj,k),encode)];
        case "define": return encode(Reflect.defineProperty(obj,k,descriptor(arg,decode)));
        default: throw new TypeError("Unknown context operation");
      }
    }
    // A getter inherited from the sandbox runs on the original instance.
    // A method retrieved through it still receives the caller's own this.
    function receiver(obj,entry) {
      const value = decode(entry);
      return obj === sandboxPrototype && refs.get(value) === 0 ? root : value;
    }
    function globalPrototype() {
      const p = Reflect.getPrototypeOf(root);
      return p === fallback ? visible : p;
    }
    // @ref LLP 0019.003#63-script-contexts — inherited sandbox values
    // take precedence on reads. Only the window's own prototype chain
    // participates in membership tests. A DOM can install the same
    // prototype on both objects, in which case one reference suffices.
    function setGlobalPrototype(p) {
      if (p === root) return false;
      const outer = sandboxPrototype;
      const layer = !outer || outer === p ? undefined : new Proxy(Object.create(p),{
        has(t,k) { return Reflect.has(t,k); },
        get(t,k,self) {
          return Reflect.get(Reflect.has(outer,k) ? outer : t,k,self);
        },
        set(t,k,v,self) {
          return Reflect.set(Reflect.has(outer,k) ? outer : t,k,v,self);
        }
      });
      if (!Reflect.setPrototypeOf(root,layer ?? p)) return false;
      visible = p;
      fallback = layer;
      return true;
    }
    function makeProxy(kind,id,tag) {
      if (kind === "revoked") {
        const pair = Proxy.revocable(tag === "function" ? function() {} : {},{});
        pair.revoke();
        return pair.proxy;
      }
      // A bound function is constructible and has no fixed prototype property.
      const target = kind === "function" ? (function() {}).bind(null) : kind === "array" ? [] : {};
      const ask = (op,key,value) => request([id,op,encode(key),value]);
      function describe(k,mirror = false) {
        const d = ask("describe",k);
        // Proxy invariants require fixed properties to exist on the target too.
        if (d && (mirror || !d.configurable)) Reflect.defineProperty(target,k,d);
        if (!d) Reflect.deleteProperty(target,k);
        return d;
      }
      // @ref LLP 0019.003#63-script-contexts — a non-extensible target
      // must have exactly the owner's keys, even before freeze fixes them.
      function ownKeys(mirror = false) {
        const keys = ask("keys");
        if (mirror || !Reflect.isExtensible(target)) {
          const present = new Set(keys);
          for (const k of Reflect.ownKeys(target)) if (!present.has(k)) Reflect.deleteProperty(target,k);
          if (mirror) for (const k of keys) describe(k,true);
        }
        return keys;
      }
      function lock() {
        if (Reflect.isExtensible(target)) {
          ownKeys(true);
          if (id === 0) Reflect.setPrototypeOf(target,ask("prototype"));
          Reflect.preventExtensions(target);
        }
      }
      const proxy = new Proxy(target,{
        getPrototypeOf(t) {
          return id === 0 ? ask("prototype") : Reflect.getPrototypeOf(t);
        },
        setPrototypeOf(t,p) {
          return id === 0 ? ask("setPrototype",p) : Reflect.setPrototypeOf(t,p);
        },
        // A subclass can inherit from a proxy. Keep its static writes and
        // accessor calls on the receiver, even across a nested callback.
        get(t,k,receiver) { return ask("get",k,encode(receiver)); },
        set(t,k,v,receiver) { return ask("set",k,[encode(v),encode(receiver)]); },
        has(t,k) {
          const found = ask("has",k);
          if (!found) Reflect.deleteProperty(t,k);
          return found;
        },
        deleteProperty(t,k) { return ask("delete",k) && Reflect.deleteProperty(t,k); },
        apply(t,self,args) { return ask("apply",self,args.map(encode)); },
        construct(t,args) { return ask("construct",undefined,args.map(encode)); },
        ownKeys() { return ownKeys(); },
        isExtensible() {
          if (!ask("extensible")) lock();
          return Reflect.isExtensible(target);
        },
        preventExtensions() {
          if (!ask("prevent")) return false;
          lock();
          return true;
        },
        getOwnPropertyDescriptor(t,k) { return describe(k); },
        defineProperty(t,k,d) {
          const ok = ask("define",k,descriptor(d,encode));
          if (ok && !d.configurable) describe(k);
          return ok;
        }
      });
      if (!inner) foreign.set(proxy,{
        collection:tag > 0 ? tag : 0,
        proxy:tag === -1,
        valueKind:tag,
        cloneable:id !== 0 && (tag === 0 || tag === 1 || tag === 2),
        prototype:() => ask("prototype"),
        snapshot:() => ask("entries"),
        inspect:options => request([id,"inspect",undefined,options]),
      });
      return proxy;
    }

    // Publish only changes since the last crossing. Enumerating descriptors
    // leaves lazy globals untouched until script code actually reads them.
    const saved = new Map();
    function same(old,d) {
      return old && d.enumerable === old.enumerable && d.configurable === old.configurable &&
        d.writable === old.writable && Object.is(old.value,d.value) && d.get === old.get && d.set === old.set;
    }
    function keys() {
      return !inner && root === globalThis ? Object.keys(root) : Reflect.ownKeys(root);
    }
    if (inner) for (const k of keys()) saved.set(k,Reflect.getOwnPropertyDescriptor(root,k));
    function changes() {
      if (direct) return null;
      const diff = [];
      // @ref LLP 0019.003#63-script-contexts — keep inherited methods
      // live without adding own keys or publishing the host Object prototype.
      if (followPrototype) {
        const p = Reflect.getPrototypeOf(root);
        const custom = p && p !== Object.prototype ? p : undefined;
        if (custom !== sandboxPrototype) {
          sandboxPrototype = custom;
          diff.push([null,encode(custom)]);
        }
      }
      const before = new Map(saved);
      for (const k of keys()) {
        const d = Reflect.getOwnPropertyDescriptor(root,k);
        if (!d) continue;
        const old = before.get(k);
        before.delete(k);
        if (same(old,d)) continue;
        append(diff,[encode(k),descriptor(d,encode)]);
        saved.set(k,d);
      }
      for (const k of before.keys()) {
        append(diff,[encode(k),undefined]);
        saved.delete(k);
      }
      return diff;
    }
    function update(diff) {
      if (diff === null) { direct = true; return; }
      for (const [key,entry] of diff) {
        if (key === null) {
          sandboxPrototype = decode(entry);
          setGlobalPrototype(globalPrototype());
          continue;
        }
        const k = decode(key);
        if (entry === undefined) {
          Reflect.deleteProperty(root,k);
          saved.delete(k);
        } else {
          const d = descriptor(entry,decode);
          // A nested call may already have performed this write. Query
          // the sandbox itself so a proxy can enforce descriptor invariants.
          if (!same(Reflect.getOwnPropertyDescriptor(root,k),d)) Object.defineProperty(root,k,d);
          saved.set(k,d);
        }
      }
    }
    function invoke(op) {
      try { return [false,dispatch(op),undefined,changes()]; }
      catch (e) { return [true,encode(e),e?.code,changes()]; }
    }
    function receive([thrown,entry,code,diff]) {
      update(diff);
      const value = decode(entry);
      if (thrown) {
        if (code !== undefined && value instanceof Error) value.code = code;
        throw value;
      }
      return value;
    }
    // @ref LLP 0019.003#63-script-contexts — reference 0 is the inner
    // global. A direct context needs no descriptor diff in either VM.
    function globalReference() {
      direct = true;
      return decode(["object",0]);
    }
    function preview(value,options) {
      if (!refs.has(value)) return;
      return request([refs.get(value),"inspect",undefined,options]);
    }
    function complete(value,keys,lexical) {
      return refs.has(value) ? request([refs.get(value),"members",keys,lexical]) : [];
    }
    // @ref LLP 0019.003#45-worker-threads — send one flat packet to the
    // owner. Only the port wrappers need to cross back by reference.
    function createPort(control) {
      return request([0,"port",encode(control)]);
    }
    function packet(port,fields,ports,force) {
      return request([refs.get(port),"packet",ports.map(([n,p]) => [n,encode(p)]),[fields,force]]);
    }
    function post(control,{fields,ids,movedPorts}) {
      const ports = movedPorts.map((port,i) => [ids[i],encode(port)]);
      return request([refs.get(control),"post",ports,fields]);
    }
    return {encode,decode,invoke,receive,changes,update,globalReference,preview,complete,createPort,packet,post,
      remote:value => refs.has(value)};
  }
}
