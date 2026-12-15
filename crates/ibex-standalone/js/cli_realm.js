// @ref LLP 0019.003#63-script-contexts — this side runs in a fresh VM.
// The parent supplies only serialized data. No CLI modules enter this realm.
export function init(codec,rpc,connect,strings,inspect,isProxy) {
  if (!strings) {
    const Denied = EvalError;
    globalThis.eval = {
      eval(_value) {
        throw new Denied("Code generation from strings disallowed for this context");
      }
    }.eval;
  }
  const {serialize,deserialize} = codec;
  // The private serializer already holds its codecs. A fresh node:vm
  // global exposes language intrinsics and console, without host APIs.
  for (const k of ["queueMicrotask","structuredClone","print","__ibex_now_ms","DOMException","TextEncoder","TextDecoder",
                   "atob","btoa","Headers","URLSearchParams","URL","Event","CustomEvent","EventTarget",
                   "AbortSignal","AbortController","Performance","performance"])
    Reflect.deleteProperty(globalThis,k);
  for (const k of ["console","Intl"])
    if (Object.hasOwn(globalThis,k)) Object.defineProperty(globalThis,k,{enumerable:false});
  const values = connect(globalThis,true,operation => {
    const response = rpc(serialize([values.changes(),operation]));
    return values.receive(deserialize(response));
  },inspect,isProxy);
  return function bridge(op,data,thrown) {
    if (op === 1)
      return serialize([thrown,values.encode(data),thrown ? data?.code : undefined,values.changes()]);
    const [changes,operation] = deserialize(data);
    values.update(changes);
    if (operation) return serialize(values.invoke(operation));
  };
}
