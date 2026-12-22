// @ref LLP 0019.003#31-paths — install before lockdown freezes URL.
// Each standalone VM retains its own Blobs until revocation or teardown.
export function init(web) {
  const {URL,Blob,crypto} = globalThis;
  const slice = Blob.prototype.slice;
  const type = Object.getOwnPropertyDescriptor(Blob.prototype,"type").get;
  const size = Object.getOwnPropertyDescriptor(Blob.prototype,"size").get;
  let objects;
  const key = value => String(value).split(/[?#]/,1)[0];

  URL.createObjectURL = function createObjectURL(obj) {
    if (!web.isBlob(obj)) throw Object.assign(
      new TypeError('The "obj" argument must be an instance of Blob'), {code:"ERR_INVALID_ARG_TYPE"});
    if (!crypto?.randomUUID) throw Object.assign(
      new Error("Creating object URLs requires crypto support"), {code:"ERR_NO_CRYPTO"});
    const id = "blob:nodedata:" + crypto.randomUUID();
    objects ??= new Map();
    objects.set(id,obj);
    return id;
  };
  URL.revokeObjectURL = function revokeObjectURL(url) {
    if (!arguments.length) throw Object.assign(new TypeError('The "url" argument must be specified'),
      {code:"ERR_MISSING_ARGS"});
    objects?.delete(key(url));
  };
  web.resolveObjectURL = function resolveObjectURL(url) {
    const blob = objects?.get(key(url));
    if (blob) return slice.call(blob,0,undefined,type.call(blob));
  };

  // A blob: request is local to this VM. Never send it to the network
  // thread. Capture the body synchronously so revoking the URL after
  // fetch() cannot invalidate an already returned response.
  web.fetchObjectURL = async function(url,get,range,signal) {
    if (signal?.aborted) throw signal.reason;
    const id = url.split("#",1)[0];
    const blob = objects?.get(id);
    if (!get || !blob) throw new TypeError("fetch failed");
    const length = size.call(blob);
    let start = 0, end = length;
    if (range != null) {
      const match = /^bytes=(\d*)-(\d*)$/i.exec(range);
      if (!match || (!match[1] && !match[2])) throw new TypeError("fetch failed");
      if (!match[1]) start = Math.max(0,length - Number(match[2]));
      else {
        start = Number(match[1]);
        if (match[2]) end = Math.min(length,Number(match[2]) + 1);
      }
      if (start >= end) throw new TypeError("fetch failed");
    }
    return web.blobResponse(blob,start,end,id,range != null);
  };
}
