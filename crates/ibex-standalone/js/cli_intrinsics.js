// @ref LLP 0019.003#3-built-in-identity-and-discovery — install language
// methods before lockdown in the CLI and in standalone script contexts.
export function init(isNativeError, source) {
  if (isNativeError && Object.isExtensible(Error) && Error.isError === undefined) {
    const methods = {isError(value) { return isNativeError(value); }};
    Object.defineProperty(Error,"isError",{value:methods.isError,writable:true,configurable:true});
  }
  if (Object.isExtensible(RegExp) && RegExp.escape === undefined) {
    const methods = {
      escape(text) {
        if (typeof text !== "string") throw new TypeError("input argument must be a string");
        const parts = [];
        for (const ch of text) {
          const n = ch.codePointAt(0);
          // An initial letter or digit might extend a preceding escape.
          const initial = !parts.length && (n >= 48 && n <= 57 || n >= 65 && n <= 90 || n >= 97 && n <= 122);
          if ("^$\\.*+?()[]{}|/".includes(ch)) parts.push("\\" + ch);
          else if (n >= 9 && n <= 13) parts.push("\\" + "tnvfr"[n-9]);
          else if (initial || ",-=<>#&!%:;@~'\"`".includes(ch) ||
                   /\s/u.test(ch) || (n >= 0xd800 && n <= 0xdfff)) {
            const hex = n.toString(16);
            parts.push(n <= 255 ? "\\x" + hex.padStart(2,"0") : "\\u" + hex.padStart(4,"0"));
          } else parts.push(ch);
        }
        return parts.join("");
      }
    };
    Object.defineProperty(RegExp,"escape",{value:methods.escape,writable:true,configurable:true});
  }
  installArrayFromAsync();
  if (source) return sourceBindings();
}

// @ref LLP 0019.003#3-built-in-identity-and-discovery — renderers and
// test clocks instrument reads of time and randomness in their own realm.
function sourceBindings() {
  const NativeDate = globalThis.Date;
  function Date(...args) {
    if (!new.target) return NativeDate();
    return Reflect.construct(NativeDate,args,new.target);
  }
  const props = Object.getOwnPropertyDescriptors(NativeDate);
  // Keep the native prototype in the chain for clocks and host APIs
  // which already captured it. Reflective tools also need own methods.
  const methods = Object.getOwnPropertyDescriptors(NativeDate.prototype);
  methods.constructor.value = Date;
  props.prototype.value = Object.create(NativeDate.prototype,methods);
  Object.defineProperties(Date,props);

  // Other math methods are also used by the host shims. Leave their
  // descriptors protected while allowing a recorder to wrap random.
  const math = Object.getOwnPropertyDescriptors(Math);
  for (const key of Reflect.ownKeys(math)) {
    if (key !== "random") math[key].writable = math[key].configurable = false;
  }
  const crypto = typeof Crypto === "function" ? Object.create(Crypto.prototype) : undefined;
  return {Date, Math:Object.create(Object.prototype,math), crypto};
}

function installArrayFromAsync() {
  // @ref LLP 0019.003#47-node-and-web-streams — install before the CLI freezes Array.
  if (!Object.isExtensible(Array) || Array.fromAsync !== undefined) return;
  const object = v => v !== null && (typeof v === "object" || typeof v === "function");
  function constructor(C) {
    if (C === Array || typeof C !== "function") return Array;
    // Only constructible targets give a Proxy a [[Construct]] method.
    // Check that without invoking the constructor or reading its prototype.
    try { new (new Proxy(C, {construct(){ return {}; }}))(); }
    catch { return Array; }
    return C;
  }
  function set(result,index,value) {
    Object.defineProperty(result,index,{value,configurable:true,enumerable:true,writable:true});
  }
  async function fromAsync(items, mapFn = undefined, thisArg = undefined) {
    if (mapFn !== undefined && typeof mapFn !== "function") throw new TypeError("mapper must be callable");
    const asyncMethod = items[Symbol.asyncIterator];
    const method = asyncMethod ?? items[Symbol.iterator];
    const C = constructor(this);
    if (method == null) {
      const n = +items.length;
      const length = n > 0 ? Math.min(Math.floor(n),Number.MAX_SAFE_INTEGER) : 0;
      const result = new C(length);
      for (let index = 0; index < length; index++) {
        const value = await items[index];
        set(result,index,mapFn ? await mapFn.call(thisArg,value,index) : value);
      }
      result.length = length;
      return result;
    }
    const iterator = Reflect.apply(method,items,[]);
    if (!object(iterator)) throw new TypeError("Iterator must be an object");
    const next = iterator.next;
    const result = new C();
    let index = 0;
    for (;;) {
      const step = Reflect.apply(next,iterator,[]);
      const part = asyncMethod == null ? step : await step;
      if (!object(part)) throw new TypeError("Iterator result must be an object");
      if (part.done) break;
      const value = asyncMethod == null ? await part.value : part.value;
      try {
        if (index >= Number.MAX_SAFE_INTEGER) throw new TypeError("Too many items");
        set(result,index,mapFn ? await mapFn.call(thisArg,value,index) : value);
        index++;
      } catch (err) {
        // Preserve the mapper error even if cleanup rejects.
        try { await iterator.return?.(); } catch {}
        throw err;
      }
    }
    result.length = index;
    return result;
  }
  Object.defineProperty(Array,"fromAsync",{value:fromAsync,writable:true,configurable:true});
}
