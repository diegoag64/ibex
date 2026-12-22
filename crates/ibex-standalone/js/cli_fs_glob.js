// @ref LLP 0019.003#31-paths — share component matching between both path
// dialects, filesystem expansion and watcher exclusions.
export function init(host, handle, files) {
  const {URL} = globalThis;
  const {modules, proc, fileURLToPath} = handle._ctx;
  const fs = modules["node:fs"], path = modules["node:path"];
  const insensitive = proc.platform === "darwin" || proc.platform === "win32";
  const typeError = (key,type,v) => handle._ctx.argumentTypeError(key,type,v);
  const fold = ch => insensitive ? ch.toLowerCase() : ch;

  // Split only at the outer level. Braces may span path separators, so
  // expand them before dividing a pattern into components.
  function choices(text) {
    const range = /^(-?\d+|[a-zA-Z])\.\.(-?\d+|[a-zA-Z])(?:\.\.(-?\d+))?$/.exec(text);
    if (range) {
      const numeric = !Number.isNaN(Number(range[1]));
      if (numeric !== !Number.isNaN(Number(range[2]))) return;
      const [a,b] = range.slice(1,3).map(s => numeric ? Number(s) : s.charCodeAt(0));
      const step = Math.abs(Number(range[3])) || 1;
      const width = range.slice(1,3).some(s => /^-?0\d/.test(s)) ? Math.max(range[1].length,range[2].length) : 0;
      if (!Number.isSafeInteger(a) || !Number.isSafeInteger(b) || !Number.isSafeInteger(step)) return;
      const count = Math.floor(Math.abs(b-a)/step)+1;
      if (count > 100000) throw new RangeError("Glob range is too large");
      return Array.from({length:count}, (_,i) => {
        const n = a + (a > b ? -step : step)*i;
        if (!numeric) return String.fromCharCode(n);
        const sign = n < 0 ? "-" : "";
        return sign + String(Math.abs(n)).padStart(width-sign.length,"0");
      });
    }
    let depth = 0, start = 0;
    const parts = [];
    for (let i=0; i<text.length; i++) {
      if (text[i] === "{") depth++;
      if (text[i] === "}") depth--;
      if (text[i] === "," && !depth) {
        parts.push(text.slice(start,i));
        start = i+1;
      }
    }
    if (parts.length) return [...parts,text.slice(start)];
  }

  function* expand(pattern) {
    const pending = [pattern];
    let count = 1;
    while (pending.length) {
      const text = pending.pop();
      let expanded = false;
      for (let start=0; start<text.length; start++) {
        if (text[start] !== "{") continue;
        let end = start+1, depth = 1;
        for (; end<text.length && depth; end++) {
          if (text[end] === "{") depth++;
          if (text[end] === "}") depth--;
        }
        if (depth) continue;
        const list = choices(text.slice(start+1,end-1));
        if (!list) continue;
        count += list.length-1;
        if (count > 100000) throw new RangeError("Too many glob alternatives");
        for (let i=list.length-1; i>=0; i--)
          pending.push(text.slice(0,start)+list[i]+text.slice(end));
        expanded = true;
        break;
      }
      if (!expanded) yield text;
    }
  }

  // A component matches a set of reachable offsets. Repetition adds each
  // offset to the worklist at most once, including for empty alternatives.
  function positions(tokens, value, start, memo) {
    // Wildcards at the start of each branch must not expose dot files.
    if (!start && value.startsWith(".")) {
      const first = tokens[0];
      if (first !== "." && first && (!first.branches || first.op === "!")) return new Set();
      if (first === "." && (value === "." || value === "..") && tokens.some(t => t !== "."))
        return new Set();
    }
    let live = new Set([start]);
    for (const token of tokens) {
      const next = new Set();
      if (token === "*") {
        let min = value.length;
        for (const i of live) min = Math.min(i,min);
        for (let j=min; j<=value.length; j++) next.add(j);
      } else if (token.branches) {
        const op = token.op;
        const work = Array.from(live);
        // Nested repetitions can reach the same branch at many offsets.
        // Scope cached results to this single input name.
        if (!memo) memo = new Map();
        if (!memo.has(token)) memo.set(token,new Map());
        const cache = memo.get(token);
        if (op === "?" || op === "*") for (const i of live) next.add(i);
        while (work.length) {
          const i = work.pop();
          let ends = cache.get(i);
          if (!ends) {
            ends = new Set();
            for (const branch of token.branches)
              for (const j of positions(branch,value,i,memo)) ends.add(j);
            cache.set(i,ends);
          }
          if (op === "!") {
            for (let j=i; j<=value.length; j++) if (!ends.has(j)) next.add(j);
          } else {
            for (const j of ends) {
              if (!next.has(j) && (op === "+" || op === "*")) work.push(j);
              next.add(j);
            }
          }
        }
      } else {
        for (const i of live) {
          if (i === value.length) continue;
          const ch = value[i];
          if (token === "?" || (typeof token === "string" ? token === fold(ch) : token.test(ch)))
            next.add(i+1);
        }
      }
      if (!next.size) return next;
      live = next;
    }
    return live;
  }

  function component(pattern) {
    if (pattern === "**") return {star:true};
    if (!/[*?\[]|[!@+]\(/.test(pattern)) return {literal:pattern};
    let index = 0;
    function parse(depth) {
      if (depth > 64) throw new RangeError("Glob groups nested too deeply");
      const tokens = [];
      while (index < pattern.length) {
        const ch = pattern[index];
        if (depth && (ch === "|" || ch === ")")) break;
        index++;
        if ("*@?!+".includes(ch) && pattern[index] === "(") {
          index++;
          const branches = [parse(depth+1)];
          while (pattern[index] === "|") { index++; branches.push(parse(depth+1)); }
          if (pattern[index] === ")") {
            index++;
            tokens.push({op:ch,branches});
            continue;
          }
          // An unclosed group is literal. Retain parsed branches so a
          // run of open parentheses takes a single pass.
          tokens.push(ch,"(");
          for (let i=0; i<branches.length; i++) {
            if (i) tokens.push("|");
            for (const t of branches[i]) tokens.push(t);
          }
          continue;
        }
        if (ch === "[") {
          const end = pattern.indexOf("]",index);
          if (end > index) {
            const body = pattern.slice(index,end);
            if (body === ".") { tokens.push("."); index = end+1; continue; }
            const range = body[0] === "!" ? "^"+body.slice(1) : body;
            try {
              tokens.push(new RegExp("["+range+"]",insensitive && body.length > 1 ? "i" : ""));
              index = end+1;
              continue;
            } catch (_) { /* Treat a malformed class literally. */ }
          }
        }
        if (ch !== "*" || tokens[tokens.length-1] !== "*") tokens.push(fold(ch));
      }
      return tokens;
    }
    const tokens = parse(0);
    return {test(value) {
      if (!value) {
        const first = tokens[0];
        if (!first?.branches || first.op === "+" ||
            (first.op === "@" && first.branches.length > 1)) return false;
        if (first.op === "@" && first.branches[0][0] === "*" && tokens.length === 1) return false;
      }
      return positions(tokens,value,0).has(value.length);
    }};
  }

  function parts(pattern) {
    const result = [];
    for (const part of pattern.split(/[\\/]+/)) {
      const prev = result[result.length-1];
      if (part === "." && result.length) continue;
      if (part === "**" && prev === "**") continue;
      if (part === ".." && prev && prev !== "**" && prev !== ".." && prev !== ".") result.pop();
      else result.push(part);
    }
    return result;
  }
  const accepts = (token,name) => token.test ? token.test(name) : name === token.literal;
  function matches(input, tokens) {
    const names = input.split(/\/+/);
    const last = tokens[tokens.length-1];
    if (names.length > 1 && names[names.length-1] === "" && last?.literal !== "" && !last?.star)
      names.pop();
    const row = new Uint8Array(names.length+1);
    row[0] = 1;
    for (const token of tokens) {
      if (token.star) {
        if (token === last && tokens.length > 1) row[names.length] = 0;
        for (let i=0; i<names.length; i++) if (row[i] && !names[i].startsWith(".")) row[i+1] = 1;
      } else {
        for (let i=names.length; i>0; i--)
          row[i] = row[i-1] && accepts(token,names[i-1]) ? 1 : 0;
        row[0] = 0;
      }
    }
    return !!row[names.length];
  }
  for (const dialect of [path.posix,path.win32]) {
    dialect.matchesGlob = function matchesGlob(input,pattern) {
      if (typeof input !== "string") throw typeError("path","string",input);
      if (typeof pattern !== "string") throw typeError("pattern","string",pattern);
      if (dialect === path.win32) input = input.replaceAll("\\","/");
      for (const expanded of expand(pattern))
        if (matches(input,parts(expanded).map(component))) return true;
      return false;
    };
  }

  // @ref LLP 0019.003#41-file-io — walk one directory at a time. A step
  // either yields a match or asks the caller to supply the result of I/O.
  function validateStrings(values,key) {
    for (let i=0; i<values.length; i++) {
      if (typeof values[i] !== "string") throw typeError(key+"["+i+"]","string",values[i]);
    }
  }
  function options(patterns,value = {}) {
    if (typeof patterns === "string") patterns = [patterns];
    else if (Array.isArray(patterns)) validateStrings(patterns,"patterns");
    else throw typeError("patterns",typeof patterns === "object" ? "Array" : "string",patterns);
    if (!value || typeof value !== "object" || Array.isArray(value)) throw typeError("options","object",value);
    const {cwd = ".", exclude, followSymlinks:follow, withFileTypes:types} = value;
    if (follow != null && typeof follow !== "boolean") throw typeError("options.followSymlinks","boolean",follow);
    const root = cwd instanceof URL ? fileURLToPath(cwd) : cwd;
    if (typeof root !== "string") throw typeError("paths[0]","string",root);
    const omit = [];
    if (Array.isArray(exclude)) {
      validateStrings(exclude,"options.exclude");
      for (const item of exclude) {
        for (const text of expand(item)) {
          const list = parts(text);
          if (list[0] === "." && list.length > 1) list.shift();
          omit.push({absolute:path.isAbsolute(text),tokens:list.map(component)});
        }
      }
    } else if (exclude != null && typeof exclude !== "function")
      throw typeError("options.exclude","function or string[]",exclude);
    const filter = typeof exclude === "function" ? exclude : null;
    return {patterns,cwd:path.resolve(root),types,follow,filter,omit};
  }

  function absent(err) {
    if (!["ENOENT","ENOTDIR","EACCES","EPERM","ELOOP"].includes(err.code)) throw err;
  }
  function read(fn,file,opts) {
    try {
      const result = fn(file,opts);
      return result instanceof Promise ? result.catch(absent) : result;
    } catch (err) { return absent(err); }
  }
  function dirent(file,stat) {
    return new fs.Dirent(path.basename(file),path.dirname(file),
      stat.isFile(),stat.isDirectory(),stat.isSymbolicLink());
  }

  const resultKey = Symbol("glob result");
  function* search(text,opts,io,seen) {
    const {cwd,follow,types,filter,omit} = opts;
    const list = parts(text);
    const root = path.parse(text).root;
    const dot = list[0] === ".";
    if (dot || root) list.shift();
    const folders = list[list.length-1] === "";
    if (folders) list.pop();
    if (!list.length) return;
    const tokens = list.map(component);
    const visited = new Set();
    const stack = [{name:root || ".",at:0}];
    function excluded(name,directory,descend = true) {
      for (const rule of omit) {
        if (rule.absolute !== !!root) continue;
        if (matches(name,rule.tokens)) return true;
        if (directory && (descend || !rule.tokens[rule.tokens.length-1]?.star)
            && matches(name+"/",rule.tokens)) return true;
      }
      return false;
    }
    function match(name,entry) {
      seen.add(name);
      return {[resultKey]:types ? entry : name};
    }

    if (excluded(root || ".",true)) return;
    if (dot && filter) {
      const stat = types && (yield read(io.lstat,cwd));
      if (types && !stat) return;
      if (yield filter(types ? new fs.Dirent(".",cwd,false,true,false) : ".")) return;
    }
    while (stack.length) {
      const {name,at,entry,ancestors,contents} = stack.pop();
      const key = at+"/"+name;
      if (visited.has(key)) continue;
      visited.add(key);
      const token = tokens[at];
      const last = at === tokens.length-1;
      if (!token) {
        if (!seen.has(name)) yield match(name,entry);
        continue;
      }
      const file = path.resolve(cwd,name);
      let parents = ancestors;
      if (follow && !contents) {
        // Include fixed prefixes and the initial cwd in the active
        // path, even for a globstar several levels into the pattern.
        const real = yield read(io.realpath,file);
        if (!real) continue;
        if (ancestors?.has(real)) {
          if (token.star && last && !seen.has(name)) yield match(name,entry);
          // An explicit ./ also permits one final literal lookup. This
          // consumes the remaining pattern and cannot restart the walk.
          const tail = tokens[at+1]?.literal;
          if (dot && token.star && !folders && at+2 === tokens.length && tail && tail !== "..")
            stack.push({name,at:at+1,entry});
          continue;
        }
        parents = new Set(ancestors);
        parents.add(real);
      }
      if (token.literal !== undefined && (!contents || token.literal === "..")) {
        // Fixed prefixes, including explicit links, need no directory scan.
        const child = path.join(name,token.literal);
        const full = path.resolve(cwd,child);
        const stat = yield read(io.lstat,full);
        if (!stat || excluded(child,stat.isDirectory(),!last || folders)) continue;
        if (stat.isSymbolicLink() && !follow && tokens[at-1]?.star && (!last || folders)) continue;
        if (folders && last && !stat.isDirectory() && !stat.isSymbolicLink()) continue;
        if (filter && !types && (!last || folders) && (yield filter(child))) continue;
        stack.push({name:child,at:at+1,entry:dirent(full,stat),
          ancestors:token.literal === ".." ? undefined : parents});
        continue;
      }

      if (token.star && last && !seen.has(name) && !excluded(name,true)) {
        let current = entry;
        if (!current) {
          const stat = yield read(io.lstat,file);
          if (!stat) continue;
          current = dirent(file,stat);
        }
        if (!folders || current.isDirectory() || current.isSymbolicLink()) yield match(name,current);
      }
      const entries = contents || (yield read(io.readdir,file,{withFileTypes:true}));
      if (!entries) continue;
      const usable = [];
      const next = tokens[at+1];
      const direct = token.star && next && (dot || (entry && accepts(next,entry.name)));
      for (const item of entries) {
        const leaf = item.name;
        const hidden = leaf.startsWith(".");
        if (token.star ? hidden && (!next || !accepts(next,leaf)) : !accepts(token,leaf)) continue;
        const child = path.join(name,leaf);
        const link = item.isSymbolicLink();
        let directory = item.isDirectory();
        if (link && follow) directory = !!(yield read(io.stat,path.resolve(cwd,child)))?.isDirectory();
        if (token.star) {
          const skip = filter && (yield filter(types ? item : leaf));
          // The next component can still match a directory whose
          // descendants are excluded by a trailing /**.
          if (!last && (!skip || direct)) usable.push(item);
          if (hidden || skip) continue;
        }
        if (excluded(child,directory,token.star || !last || folders)) continue;
        if (!token.star && last && !folders) {
          if (!seen.has(child)) yield match(child,item);
          continue;
        }
        // A matching link may consume one component without enabling
        // unbounded recursion through links.
        const peek = token.star && link && !follow && (dot || (next && accepts(next,leaf)));
        if (directory || (peek && (!last || folders))) {
          if (filter && !types && (yield filter(child))) continue;
          stack.push({name:child,at:directory && token.star ? at : at+1,
            entry:item,ancestors:parents});
        } else if (token.star && last && !folders && !seen.has(child)) yield match(child,item);
      }
      // ** may consume no components. Reuse the directory listing for
      // that branch and visit it before descending into the subfolders.
      if (token.star && !last) stack.push({name,at:at+1,entry,contents:usable,ancestors:parents});
    }
  }

  function* walk(opts,io) {
    const seen = new Set();
    for (const pattern of opts.patterns) {
      for (const text of expand(pattern)) yield* search(text,opts,io,seen);
    }
  }
  const sync = {lstat:fs.lstatSync,stat:fs.statSync,realpath:fs.realpathSync,readdir:fs.readdirSync};
  fs.globSync = function globSync(patterns,value) {
    const steps = walk(options(patterns,value),sync);
    const out = [];
    let item = steps.next();
    while (!item.done) {
      if (item.value?.[resultKey] !== undefined) out.push(item.value[resultKey]);
      item = steps.next(item.value);
    }
    return out;
  };
  async function* iterate(opts) {
    const steps = walk(opts,fs.promises);
    let item = steps.next();
    while (!item.done) {
      if (item.value?.[resultKey] !== undefined) {
        yield item.value[resultKey];
        item = steps.next();
      } else item = steps.next(await item.value);
    }
  }
  async function collect(opts) {
    const out = [];
    for await (const entry of iterate(opts)) out.push(entry);
    return out;
  }
  fs.glob = function glob(patterns,value,cb) {
    if (typeof value === "function") { cb = value; value = undefined; }
    if (typeof cb !== "function") throw typeError("cb","function",cb);
    collect(options(patterns,value)).then(out => proc.nextTick(cb,null,out),err => proc.nextTick(cb,err));
  };
  fs.promises.glob = async function* glob(patterns,value) {
    for await (const entry of iterate(options(patterns,value))) yield entry;
  };
  return files;
}
