// @ref LLP 0019.003#41-file-io — one traversal for cpSync, cp and promises.cp.
// Each yield produces either the result of a synchronous operation or the
// promise for the same operation on the file workers.
export function init(host, handle, files) {
  const {modules, proc} = handle._ctx;
  const fs = modules["node:fs"], path = modules["node:path"];
  const {toPathStr, checkInt, fsError} = files.validators;
  const sync = {};
  for (const op of ["lstat","stat","mkdir","readdir","readlink","symlink","realpath",
                    "unlink","chmod","copyFile","utimes"]) sync[op] = fs[op+"Sync"];

  function options(value = {}) {
    if (!value || typeof value !== "object" || Array.isArray(value))
      throw handle._ctx.argumentTypeError("options","object",value);
    const opts = {};
    for (const key of ["dereference","errorOnExist","force","preserveTimestamps","recursive","verbatimSymlinks"]) {
      const flag = value[key];
      if (typeof flag !== "boolean" && (flag !== undefined || Object.hasOwn(value,key)))
        throw handle._ctx.argumentTypeError("options."+key,"boolean",flag);
      opts[key] = flag === undefined ? key === "force" : flag;
    }
    opts.filter = value.filter;
    if (opts.filter !== undefined && typeof opts.filter !== "function")
      throw handle._ctx.argumentTypeError("options.filter","function",opts.filter);
    const mode = value.mode;
    opts.mode = mode === undefined ? 0 : checkInt(mode,"mode",7);
    if (opts.dereference && opts.verbatimSymlinks)
      throw fsError("ERR_INCOMPATIBLE_OPTION_PAIR",
        'Option "dereference" cannot be used in combination with option "verbatimSymlinks"');
    return opts;
  }

  function cpError(code, title, reason, file, message, direct) {
    if (direct) return fsError(code,direct,Error);
    const errno = modules["node:os"].constants.errno[reason];
    const info = {message,path:file,syscall:"cp",errno,code:reason};
    const err = fsError(code,title+": cp returned "+reason+" ("+message+") "+file,Error);
    return Object.assign(err,{info,errno,syscall:"cp",path:file});
  }
  function invalid(file, message, direct) {
    return cpError("ERR_FS_CP_EINVAL","Invalid src or dest","EINVAL",file,message,direct);
  }
  function contains(parent, child) {
    const rel = path.relative(parent,child);
    return rel !== ".." && !rel.startsWith(".."+path.sep) && !path.isAbsolute(rel);
  }
  function missing(err) {
    if (err.code !== "ENOENT") throw err;
  }
  function optional(read, file, opts) {
    try {
      const value = read(file,opts);
      return value instanceof Promise ? value.catch(missing) : value;
    } catch (err) { return missing(err); }
  }

  function* copy(source, destination, opts, io) {
    const direct = io === sync;
    const inspect = opts.dereference ? io.stat : io.lstat;
    const big = {bigint:true};
    const ancestry = new Set();
    const stack = [{src:source,dest:destination,root:true}];
    while (stack.length) {
      const {src,dest,root,leave,mode} = stack.pop();
      if (leave) {
        ancestry.delete(leave);
        if (mode !== undefined) yield io.chmod(dest,mode);
        continue;
      }
      if (opts.filter) {
        const include = opts.filter(src,dest);
        if (direct && typeof include?.then === "function")
          throw fsError("ERR_INVALID_RETURN_VALUE",
            'Expected boolean to be returned from the "filter" function but got an instance of Promise.');
        if (!(yield include)) continue;
      }

      const from = yield inspect(src,big);
      const to = yield optional(inspect,dest,big);
      const dir = from.isDirectory();
      if (to) {
        if (from.dev === to.dev && from.ino === to.ino && from.ino !== 0n)
          throw invalid(dest,"src and dest cannot be the same",direct && "src and dest cannot be the same "+dest);
        if (dir !== to.isDirectory()) {
          const a = dir ? "directory" : "non-directory", b = dir ? "non-directory" : "directory";
          const message = "overwrite "+b+" "+dest+" with "+a+" "+src;
          throw cpError(dir ? "ERR_FS_CP_DIR_TO_NON_DIR" : "ERR_FS_CP_NON_DIR_TO_DIR",
            "Cannot overwrite "+b+" with "+a,dir ? "EISDIR" : "ENOTDIR",dest,
            "cannot "+message,direct && "Cannot "+message);
        }
      }
      const parent = path.dirname(path.resolve(dest));
      if (dir) {
        // Resolve the nearest existing parent even when the destination
        // itself is missing. An intervening link can lead back into src.
        let nested = contains(src,dest);
        if (!nested && (root || opts.dereference)) {
          const actual = yield io.realpath(src);
          let ancestor = parent;
          while (true) {
            const real = yield optional(io.realpath,ancestor);
            if (real !== undefined) { nested = contains(actual,real); break; }
            const next = path.dirname(ancestor);
            if (next === ancestor) break;
            ancestor = next;
          }
        }
        if (nested) throw invalid(dest,"cannot copy "+src+" to a subdirectory of self "+dest,
          direct && "Cannot copy "+src+path.sep+" to a subdirectory of self "+dest);
      }
      if (root && !to) yield io.mkdir(parent,{recursive:true});
      if (dir && !opts.recursive)
        throw cpError("ERR_FS_EISDIR","Path is a directory","EISDIR",src,src+" is a directory (not copied)",
          direct && "Recursive option not enabled, cannot copy a directory: "+src+path.sep);
      if (to && !opts.force && opts.errorOnExist)
        throw cpError("ERR_FS_CP_EEXIST","Target already exists","EEXIST",dest,dest+" already exists");
      if (dir) {
        const key = from.ino === 0n ? path.resolve(src) : from.dev+":"+from.ino;
        if (ancestry.has(key)) throw invalid(src,"cannot recursively copy a directory through itself");
        ancestry.add(key);
        if (!to) yield io.mkdir(dest);
        stack.push({dest,leave:key,mode:to ? undefined : Number(from.mode) & 0o7777});
        const names = yield io.readdir(src);
        for (let i=names.length-1; i>=0; i--) {
          stack.push({src:path.join(src,names[i]),dest:path.join(dest,names[i])});
        }
      } else if (from.isSymbolicLink()) {
        const link = yield io.readlink(src);
        const target = path.resolve(path.dirname(src),link);
        if (to?.isSymbolicLink()) {
          const other = path.resolve(parent,yield io.readlink(dest));
          // A second tree copy can replace a link to a regular file.
          // Only directories have descendants to protect.
          const resolved = yield io.stat(src);
          if (resolved.isDirectory() || (root && direct && target === other)) {
            if (contains(target,other)) throw invalid(dest,"cannot copy "+target+" to a subdirectory of self "+other);
            if (contains(other,target)) throw cpError("ERR_FS_CP_SYMLINK_TO_SUBDIRECTORY",
              "Cannot overwrite symlink in subdirectory of self","EINVAL",dest,
              "cannot overwrite "+other+" with "+target);
          }
          yield io.unlink(dest);
        }
        yield io.symlink(opts.verbatimSymlinks ? link : target,dest);
      } else if (from.isFile() || from.isBlockDevice() || from.isCharacterDevice()) {
        if (to && !opts.force) continue;
        // Node's unfiltered synchronous tree walk writes existing files
        // in place. Its per-file path instead replaces the directory entry.
        const tree = direct && !root && !opts.filter;
        if (to && (!tree || !to.isFile() || (opts.dereference && io.lstat(dest).isSymbolicLink())))
          yield io.unlink(dest);
        if (tree) {
          try { io.copyFile(src,dest); }
          catch (err) {
            if (err.code !== "EACCES") throw err;
            const pathName = path.dirname(dest);
            throw Object.assign(new Error("EACCES, Permission denied '" + pathName + "'"),
              {code:err.code, errno:-err.errno, syscall:"cp", path:pathName});
          }
        } else yield io.copyFile(src,dest,opts.mode);
        if (opts.preserveTimestamps) {
          const times = yield io.stat(src);
          yield io.utimes(dest,times.atime,times.mtime);
        }
      } else {
        const kind = from.isSocket() ? "SOCKET" : from.isFIFO() ? "FIFO_PIPE" : "UNKNOWN";
        throw cpError("ERR_FS_CP_"+kind,"Cannot copy a special file","EINVAL",src,"cannot copy "+src);
      }
    }
  }

  function prepare(src,dest,value,io) {
    const opts = options(value);
    return copy(toPathStr(src,"src"),toPathStr(dest,"dest"),opts,io);
  }
  async function execute(steps) {
    let item = steps.next();
    while (!item.done) item = steps.next(await item.value);
  }
  fs.cpSync = function cpSync(src,dest,value) {
    const steps = prepare(src,dest,value,sync);
    let item = steps.next();
    while (!item.done) item = steps.next(item.value);
  };
  fs.cp = function cp(src,dest,value,cb) {
    if (typeof value === "function") { cb = value; value = undefined; }
    const steps = prepare(src,dest,value,fs.promises);
    if (typeof cb !== "function") throw handle._ctx.argumentTypeError("cb","function",cb);
    execute(steps).then(() => proc.nextTick(cb,null,undefined),err => proc.nextTick(cb,err));
  };
  fs.promises.cp = async function cp(src,dest,value) {
    return execute(prepare(src,dest,value,fs.promises));
  };
  return files;
}
