// @ref LLP 0019.003#47-node-and-web-streams — install before the CLI freezes Array.
export function init() {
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
