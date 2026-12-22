// @ref LLP 0019.003#46-test-runner — fork the current executable. Results
// cross the IPC channel and never depend on parsing application output.
export function init(host, handle) {
  const ctx = handle._ctx;
  const {proc,modules} = ctx;
  // @ref LLP 0019.004#5-where-to-enforce — use a fresh VM under the same native policy.
  const restricted = !!ctx.getOsInfo().restricted;
  const token = "NODE_IBEX_TEST";
  const now = () => modules["node:perf_hooks"].performance.now();
  const time = value => String(Math.round((value || 0) * 1000000) / 1000000);
  function pattern(value) {
    if (value instanceof RegExp) return value;
    const match = /^\/(.+)\/([imu]*)$/.exec(value);
    return match ? new RegExp(match[1],match[2]) : new RegExp(value);
  }
  const patterns = list => list == null ? [] : (Array.isArray(list) ? list : [list]).map(pattern);
  ctx.beginTestSetup = () => {
    const setup = ctx.testSetup = {};
    return () => {
      if (ctx.testSetup !== setup) return;
      delete ctx.testSetup;
      setup.resume?.();
    };
  };
  ctx.testOptions = () => {
    if ((!proc.send && !ctx.testPort) || !proc.env.IBEX_TEST_OPTIONS) {
      const opts = ctx.directReports;
      return opts ? {...opts,seed:randomSettings(opts,true)} : {};
    }
    const opts = JSON.parse(proc.env.IBEX_TEST_OPTIONS);
    return {...opts,match:patterns(opts.match),skip:patterns(opts.skip),child:true};
  };

  // @ref LLP 0019.003#46-test-runner — one run, independent output
  // streams. Never close the caller's stdout or stderr.
  function destinations(names,paths) {
    if (!names.length && !paths.length) names.push("spec");
    if (names.length === 1 && !paths.length) paths.push("stdout");
    if (names.length !== paths.length) {
      const list = modules["node:util"].inspect(names);
      throw Object.assign(new TypeError("The argument '--test-reporter' must match the number of specified "+
        "'--test-reporter-destination'. Received "+list),{code:"ERR_INVALID_ARG_VALUE"});
    }
  }

  function reportError(err,stream) {
    const origin = stream ? "\nEmitted 'error' event on "+stream.constructor.name+" instance" : "";
    console.error((err?.code ? "["+err.code+"] " : "") + (err?.stack || err) + origin);
    proc.exit(7);
  }
  function destination(path) {
    if (path === "stdout" || path === "stderr") return {write:chunk=>proc[path].write(chunk),close() {}};
    const fs = modules["node:fs"];
    const fd = fs.openSync(path,"w");
    let closed = false;
    return {
      write(chunk) {
        const buf = typeof chunk === "string" ? ctx.Buffer.from(chunk) : chunk;
        for (let n = 0; n < buf.length;) {
          const written = fs.writeSync(fd,buf,n,buf.length-n);
          if (!written) throw Error("Could not write report to "+path);
          n += written;
        }
      },
      close() {
        if (!closed) {
          closed = true;
          fs.closeSync(fd);
        }
      }
    };
  }
  function sink(name,custom,path) {
    const target = destination(path);
    let stopped = false;
    function stop(err,stream) {
      if (stopped) return;
      stopped = true;
      try { target.close(); } catch (e) { err ??= e; }
      if (err) reportError(err,stream);
    }
    if (!custom) {
      const send = formatter(ctx,name,target.write);
      return (type,data) => {
        if (stopped) return;
        try { send(type,data); }
        catch (err) { stop(err); }
        if (!type) stop();
      };
    }
    const {Readable,Transform} = modules["node:stream"];
    const input = new Readable({objectMode:true,read() {}});
    // compose propagates errors and aborts if a reporter returns
    // before reading its input. Keep the destination open through flush.
    const stage = custom.prototype instanceof Transform ? new custom() : custom;
    const result = input.compose(stage);
    result.on("error",err=>stop(err,result));
    result.on("data",chunk=>{
      try { target.write(chunk); } catch (err) { result.destroy(err); }
    });
    const closed = Promise.withResolvers();
    result.once("close",()=>{ stop(); closed.resolve(); });
    return (type,data) => {
      if (!stopped) input.push(type ? {type,data} : null);
      if (!type) return closed.promise;
    };
  }
  async function outputs(names,paths,load) {
    const custom = [];
    for (const name of names) {
      if (Object.hasOwn(modules["node:test/reporters"],name)) {
        custom.push(null);
        continue;
      }
      const value = (await load(name)).default;
      if (typeof value !== "function" && !(value instanceof modules["node:stream"].Transform))
        throw ctx.argumentTypeError("reporter","function",value);
      custom.push(value);
    }
    const sinks = [];
    const send = (type,data) => {
      if (!type) return Promise.all(sinks.map(write=>write()));
      for (const write of sinks) write(type,data);
    };
    try {
      for (let i = 0; i < names.length; ++i) sinks.push(sink(names[i],custom[i],paths[i]));
    } catch (err) {
      send();
      throw err;
    }
    return send;
  }

  let reporters;
  Object.defineProperty(modules,"node:test/reporters",{
    enumerable:true, get() { return reporters ??= builtins(ctx); }
  });

  function counters() {
    return {__proto__:null,tests:0,failed:0,passed:0,cancelled:0,skipped:0,todo:0,topLevel:0,suites:0};
  }
  function count(counts,node) {
    if (node.suite) counts.suites++;
    else {
      counts.tests++;
      if (node.skip) counts.skipped++;
      else if (node.todo) counts.todo++;
      else if (node.cancelled) counts.cancelled++;
      else if (node.error) counts.failed++;
      else counts.passed++;
    }
  }
  function reporter(sink, stream, seed, forceExit) {
    const start = now();
    const counts = counters();
    const pending = [];
    let serial = 0, success = true, ended = false;
    function send(type,data) {
      if (sink) sink(type,data);
      else {
        stream.emit(type,data);
        stream.push({type,data});
      }
    }
    function diagnostic(message,nesting = 0,level = "info") {
      send("test:diagnostic",{message,nesting,level});
    }
    function visit(node, nesting, testNumber, parentId, local) {
      const {name,file,suite,error,todo,skip,expectFailure} = node;
      const children = node.children || [];
      const type = suite ? "suite" : "test";
      const info = {name,file,nesting,testId:++serial,parentId,tags:node.tags || [],entryFile:file};
      send("test:enqueue",{...info,type});
      send("test:dequeue",{...info,type});
      const details = {type,duration_ms:node.duration || 0};
      if (error) details.error = Object.assign(new Error(error.message),error);
      const data = {...info,testNumber,details};
      if (skip) data.skip = skip;
      if (todo) data.todo = todo;
      if (expectFailure) data.expectFailure = true;
      const complete = () => send("test:complete",{...data,details:{...details,passed:!error}});
      // Node announces a parent only when the first result is
      // ready. A leaf's completion precedes the ordered start events.
      pending.push(info);
      if (!children.length) {
        complete();
        for (const item of pending) send("test:start",item);
        pending.length = 0;
      }
      for (let i = 0; i < children.length; ++i) visit(children[i],nesting+1,i+1,info.testId,local);
      if (children.length) {
        complete();
        send("test:plan",{nesting:nesting+1,count:children.length,file,entryFile:file});
      }
      send(error ? "test:fail" : "test:pass",data);
      count(counts,node);
      if (local) count(local,node);
      if (error && !todo) {
        success = false;
        if (sink) proc.exitCode = 1;
      }
      for (const msg of node.messages || []) diagnostic(msg.message,nesting,msg.level);
    }
    return {
      add(node,local) {
        if (local) local.topLevel++;
        visit(node,0,++counts.topLevel,0,local);
      },
      // File lifecycle events belong to the coordinator. The file is
      // only a counted test if it returned no tests or failed separately.
      file(file,name,index) {
        const info = {file,entryFile:file,name,nesting:0,testId:index,parentId:0,type:"test"};
        send("test:enqueue",info);
        send("test:dequeue",info);
        return (local,passed,duration_ms) => {
          if (local.topLevel) send("test:summary",{file,success:passed,counts:local,duration_ms});
          send("test:complete",{...info,testNumber:index,details:{type:"test",passed,duration_ms}});
        };
      },
      output(file,kind,message) {
        send("test:" + kind,{file,entryFile:file,message});
      },
      end() {
        if (ended) return;
        ended = true;
        const duration_ms = now() - start;
        send("test:plan",{nesting:0,count:counts.topLevel});
        if (seed != null) diagnostic("Randomized test order seed: "+seed);
        for (const [key,value] of Object.entries({tests:counts.tests,suites:counts.suites,
          pass:counts.passed,fail:counts.failed,cancelled:counts.cancelled,skipped:counts.skipped,
          todo:counts.todo,duration_ms:time(duration_ms)})) diagnostic(key + " " + value);
        send("test:summary",{success,counts,duration_ms});
        const done = sink?.();
        stream?.push(null);
        if (sink && forceExit) Promise.resolve(done).then(()=>proc.exit(proc.exitCode ?? 0));
        return done;
      }
    };
  }
  ctx.testReport = config => {
    if (!config.child) {
      if (!ctx.directReports) return reporter(formatter(ctx,"spec",chunk=>proc.stdout.write(chunk)));
      const {names,paths,load} = ctx.directReports;
      destinations(names,paths);
      // Direct registration is synchronous. Defer any emitted records
      // only until the custom module finishes loading.
      const queue = [];
      let send;
      const ready = outputs(names,paths,load).then(write=>{
        send = write;
        for (const [type,data] of queue) send(type,data);
        queue.length = 0;
      },err=>reportError(err));
      return reporter((type,data)=>{
        if (send) return send(type,data);
        if (!type) return ready.then(()=>send());
        queue.push([type,data]);
      },undefined,config.seed);
    }
    // Under --test-force-exit, wait for the last IPC write before
    // exiting even if user code has left other handles open.
    let pending;
    return {
      add(node) {
        if (node.error && !node.todo) proc.exitCode = 1;
        const message = {cmd:token,node};
        if (ctx.testPort) return ctx.testPort.postMessage(message);
        if (config.forceExit) pending = new Promise(resolve=>proc.send(message,resolve));
        else proc.send(message);
      },
      end() { return pending; }
    };
  };

  function discover(cwd, files) {
    const path = modules["node:path"], fs = modules["node:fs"];
    if (files !== undefined && !Array.isArray(files))
      throw Object.assign(new TypeError("files must be an array"),{code:"ERR_INVALID_ARG_TYPE"});
    const entries = new Set();
    function walk(dir, all, glob) {
      for (const item of fs.readdirSync(dir,{withFileTypes:true})) {
        const name = item.name;
        const filename = path.join(dir,name);
        if (item.isDirectory()) {
          if (name !== "node_modules" && name !== ".git") walk(filename,all || name === "test",glob);
        } else if (item.isFile()) {
          if (glob ? glob.test(filename) :
            (/\.[cm]?[jt]s$/.test(name) && (all || /^(?:test(?:-.+)?|.+[._-]test)\.[cm]?[jt]s$/.test(name))))
            entries.add(filename);
        }
      }
    }
    if (files === undefined) walk(cwd,path.basename(cwd) === "test");
    else for (const file of files) {
      const full = path.resolve(cwd,file);
      if (/[*?]/.test(full)) {
        const base = full.slice(0,full.search(/[*?]/));
        const expr = full.replace(/[.+^$\x7b\x7d()|[\]\\]/g,"\\$&")
          .replace(/\*\*\/|\*\*|\*|\?/g, part => part === "**/" ? "(?:.*/)?" :
            part === "**" ? ".*" : part === "*" ? "[^/]*" : "[^/]");
        walk(base.slice(0,base.lastIndexOf("/")) || "/",false,new RegExp("^" + expr + "$"));
      } else if (fs.statSync(full).isDirectory()) walk(full,true);
      else entries.add(full);
    }
    return Array.from(entries).sort();
  }

  function invalid(key,why,value) {
    const message = "The property 'options."+key+"' "+why+". Received "+modules["node:util"].inspect(value);
    throw Object.assign(new TypeError(message),{code:"ERR_INVALID_ARG_VALUE"});
  }
  function shardNumber(name,value,max) {
    const key = "options.shard."+name;
    if (typeof value !== "number") throw ctx.argumentTypeError(key,"number",value);
    if (!Number.isInteger(value) || value < 1 || value > max) {
      const range = Number.isInteger(value) ? ">= 1 && <= "+max : "an integer";
      throw Object.assign(new RangeError('The value of "'+key+'" is out of range. It must be '+range+'. Received '+value),
        {code:"ERR_OUT_OF_RANGE"});
    }
    return value;
  }
  // @ref LLP 0019.003#46-test-runner — Mulberry32 matches Node
  // v26.7.0 internal/test_runner/utils.js. Each queue owns its draw
  // state. Removing one candidate must preserve the order of the rest.
  ctx.testDraw = seed => {
    if (seed == null) return;
    return length => {
      if (length < 2) return 0;
      seed = (seed + 0x6d2b79f5) >>> 0;
      const x = Math.imul(seed ^ (seed >>> 15),seed | 1);
      const y = x ^ (x + Math.imul(x ^ (x >>> 7),x | 61));
      return Math.floor(((y ^ (y >>> 14)) >>> 0) * length / 4294967296);
    };
  };
  ctx.testOrder = (list,draw) => {
    const out = [];
    while (list.length) out.push(list.splice(draw(list.length),1)[0]);
    return out;
  };
  function randomSettings(options,cli) {
    const {watch,rerunFailuresFilePath,randomize,randomSeed,forceExit} = options;
    for (const key of ["randomize","forceExit"]) {
      if (options[key] != null && typeof options[key] !== "boolean")
        throw ctx.argumentTypeError("options."+key,"boolean",options[key]);
    }
    if (watch && forceExit) invalid("forceExit","is not supported with watch mode",true);
    if (randomSeed != null) {
      if (typeof randomSeed !== "number") throw ctx.argumentTypeError("options.randomSeed","number",randomSeed);
      if (!Number.isInteger(randomSeed) || randomSeed < 0 || randomSeed > 4294967295) {
        const key = cli ? "--test-random-seed" : "options.randomSeed";
        const range = Number.isInteger(randomSeed) ? ">= 0 && <= 4294967295" : "an integer";
        throw Object.assign(new RangeError('The value of "'+key+'" is out of range. It must be '+range+'. Received '+randomSeed),
          {code:"ERR_OUT_OF_RANGE"});
      }
    }
    if (!randomize && randomSeed == null) return;
    const key = randomSeed == null ? "randomize" : "randomSeed";
    if (watch) invalid(key,"is not supported with watch mode",options[key]);
    if (rerunFailuresFilePath != null) invalid(key,"is not supported with rerun failures mode",options[key]);
    return randomSeed ?? Math.floor(Math.random()*4294967296);
  }

  let TestsStream;
  function run(options = {}, format, setup) {
    if (options == null || typeof options !== "object" || Array.isArray(options))
      throw ctx.argumentTypeError("options","object",options);
    if (options.cwd !== undefined && typeof options.cwd !== "string")
      throw ctx.argumentTypeError("options.cwd","string",options.cwd);
    if (options.setup != null && typeof options.setup !== "function")
      throw ctx.argumentTypeError("options.setup","function",options.setup);
    const seed = randomSettings(options,!!format);
    const {files:explicit,globPatterns,shard} = options;
    if (explicit != null && !Array.isArray(explicit)) throw ctx.argumentTypeError("options.files","Array",explicit);
    if (globPatterns != null && !Array.isArray(globPatterns)) throw ctx.argumentTypeError("options.globPatterns","Array",globPatterns);
    if (globPatterns?.length && explicit?.length)
      invalid("globPatterns","is not supported when specifying 'options.files'",globPatterns);
    let index, total;
    if (shard != null) {
      if (typeof shard !== "object" || Array.isArray(shard)) throw ctx.argumentTypeError("options.shard","object",shard);
      if (options.watch) invalid("shard","shards not supported with watch mode",options.watch);
      total = shardNumber("total",shard.total,Number.MAX_SAFE_INTEGER);
      index = shardNumber("index",shard.index,total);
    }
    const {isolation = "process"} = options;
    if (isolation !== "none" && isolation !== "process")
      throw Object.assign(new TypeError("Invalid test isolation"),{code:"ERR_INVALID_ARG_VALUE"});
    const path = modules["node:path"];
    const limit = options.concurrency === false ? 1 :
      typeof options.concurrency === "number" ? options.concurrency : Math.max(1,modules["node:os"].availableParallelism()-1);
    if (!Number.isInteger(limit) || limit < 1)
      throw Object.assign(new RangeError("Invalid test concurrency"),{code:"ERR_OUT_OF_RANGE"});
    if (options.timeout != null && !(options.timeout >= 0 && options.timeout <= 2147483647))
      throw Object.assign(new RangeError("Invalid test timeout"),{code:"ERR_OUT_OF_RANGE"});
    TestsStream ??= class TestsStream extends modules["node:stream"].Readable {
      _read() {}
    };
    const stream = new TestsStream({objectMode:true});
    if (ctx.testOptions().child) {
      proc.emitWarning("node:test run() is being called recursively within a test file. skipping running files.");
      proc.nextTick(()=>reporter(format,stream).end());
      return stream;
    }
    const match = patterns(options.testNamePatterns), skip = patterns(options.testSkipPatterns);
    const config = {only:options.only,timeout:options.timeout,match,skip,seed,forceExit:options.forceExit};
    function entries(cwd) {
      // Programmatic runs pass each entry to its own worker. Preserve
      // duplicates and let that worker report a missing entry as a test.
      let list;
      if (explicit) list = explicit.map(file=>path.resolve(cwd,file));
      else if (globPatterns?.length) {
        list = modules["node:fs"].globSync(globPatterns,{cwd}).map(file=>path.resolve(cwd,file)).sort();
      } else {
        const files = setup && proc.argv.length > 1 ? proc.argv.slice(1) : undefined;
        try { list = discover(cwd,files); }
        catch (err) {
          if (setup || (err.code !== "ENOENT" && err.code !== "ENOTDIR")) throw err;
          list = [];
        }
      }
      if (shard != null) list = list.filter((_,i)=>i % total === index-1);
      return seed != null && isolation === "process" ? ctx.testOrder(list,ctx.testDraw(seed)) : list;
    }
    if (isolation === "none") {
      if (options.env != null)
        invalid("env","is not supported with isolation='none'",options.env);
      if (!ctx.loadTestFile)
        throw Object.assign(new Error("In-process tests require a native source file"),{code:"ERR_NOT_IMPLEMENTED"});
      // @ref LLP 0019.003#46-test-runner — start setup inside the new
      // registration scope, so preloaded hooks apply to all files.
      config.workerId = 1;
      proc.env.NODE_TEST_WORKER_ID = "1";
      void modules["node:test"];
      const output = reporter(format,stream,seed,options.forceExit);
      async function prepare() {
        if (options.setup) await options.setup(stream);
        await setup?.(true);
        const cwd = path.resolve(options.cwd || proc.cwd());
        return entries(cwd);
      }
      proc.nextTick(() => {
        const task = ctx.collectTests(config,output,prepare)
          .then(()=>output.end(),err=>stream.destroy(err));
        if (format) handle.watchEntry(task);
      });
      return stream;
    }
    const cwd = path.resolve(options.cwd || proc.cwd());
    const files = entries(cwd);
    const output = reporter(format,stream,seed,options.forceExit);
    const shared = {...config,match:match.map(String),skip:skip.map(String)};
    let cursor = 0, interrupted = false;
    const workers = new Set();
    const pending = [];
    // Workers can finish in any order. Forward the current file as
    // events arrive. Buffer only later trees until their turn.
    function flush() {
      while (pending.length) {
        const row = pending[0];
        for (const node of row.nodes) output.add(node,row.counts);
        row.nodes.length = 0;
        if (!row.done) return;
        row.complete(row.counts,row.passed,row.duration);
        pending.shift();
      }
    }
    function interrupt() {
      interrupted = true;
      proc.exitCode ||= 1;
      for (const child of workers) restricted ? child.terminate() : child.kill();
    }
    if (format && !restricted) proc.once("SIGINT",interrupt);
    async function worker(workerId) {
      while (!interrupted && cursor < files.length) {
        const file = files[cursor++];
        const name = path.relative(cwd,file);
        const start = now();
        const row = {nodes:[],counts:counters(),complete:output.file(file,name,cursor)};
        pending.push(row);
        const env = {...(options.env ?? proc.env),NODE_TEST_CONTEXT:"child-v8",
          NODE_TEST_WORKER_ID:String(workerId),IBEX_TEST_OPTIONS:JSON.stringify({...shared,workerId})};
        await new Promise(resolve => {
          let child, error, received = 0, failed = false;
          function finish(code,signal) {
            workers.delete(child);
            if (interrupted) { resolve(); return; }
            if (!received || ((code !== 0 || signal) && !failed)) {
              const problem = code !== 0 || signal || error;
              row.nodes.push({name,file,duration:now()-start,error:problem && {
                message:error?.message || "test failed",code:"ERR_TEST_FAILURE",
                failureType:"testCodeFailure",exitCode:code,signal
              }});
            }
            row.done = true;
            row.passed = !failed && !error && code === 0 && !signal;
            row.duration = now()-start;
            flush();
            resolve();
          }
          try {
            if (restricted) {
              if (cwd !== proc.cwd()) throw Error("Restricted test workers require the launch directory");
              child = new modules["node:worker_threads"].Worker(file,{
                argv:options.argv || [],env,execArgv:options.execArgv || [],stdout:true,stderr:true
              });
            } else child = modules["node:child_process"].fork(file,options.argv || [],{
              cwd,env,execArgv:options.execArgv || proc.execArgv,silent:true,signal:options.signal
            });
          } catch (err) { error = err; finish(1); return; }
          workers.add(child);
          child.on("error",err => { error = err; });
          child.on(restricted ? "message" : "internalMessage",msg => {
            if (interrupted || msg.cmd !== token) return;
            received++;
            if (msg.node.error && !msg.node.todo) failed = true;
            row.nodes.push(msg.node);
            if (pending[0] === row) flush();
          });
          child.stdout.setEncoding("utf8").on("data",data => output.output(file,"stdout",data));
          child.stderr.setEncoding("utf8").on("data",data => output.output(file,"stderr",data));
          child.on(restricted ? "exit" : "close",finish);
          if (!restricted) child.stdin.end();
        });
      }
    }
    async function start() {
      if (options.setup) await options.setup(stream);
      const tasks = [];
      for (let i = 0; i < Math.min(files.length,limit); i++) tasks.push(worker(i+1));
      await Promise.all(tasks);
    }
    proc.nextTick(() => {
      start().finally(()=>{
        if (format && !restricted) proc.removeListener("SIGINT",interrupt);
      }).then(() => output.end(),err => stream.destroy(err));
    });
    return stream;
  }
  ctx.runTests = options => run(options);

  ctx.testCLI = async (args,execArgv,setup,load) => {
    const testNamePatterns = [], testSkipPatterns = [];
    const options = {execArgv,testNamePatterns,testSkipPatterns};
    const names = [], paths = [];
    try {
      for (let i = 0; i < args.length; i++) {
        const arg = args[i];
        const eq = arg.indexOf("=");
        const name = eq < 0 ? arg : arg.slice(0,eq);
        function value() {
          const v = eq < 0 ? args[++i] : arg.slice(eq+1);
          if (!v) throw Error(name + " requires an argument");
          return v;
        }
        if (name === "--test-name-pattern") testNamePatterns.push(value());
        else if (name === "--test-skip-pattern") testSkipPatterns.push(value());
        else if (name === "--test-concurrency") {
          const limit = Number(value());
          options.concurrency = limit === 0 ? undefined : limit;
        }
        else if (name === "--test-timeout") options.timeout = Number(value());
        else if (name === "--test-shard") {
          const match = /^(\d+)\/(\d+)$/.exec(value());
          if (!match) invalid("shard","must have the form index/total",arg);
          const total = shardNumber("total",Number(match[2]),Number.MAX_SAFE_INTEGER);
          options.shard = {index:shardNumber("index",Number(match[1]),total),total};
        }
        else if (name === "--test-isolation") options.isolation = value();
        else if (name === "--test-reporter") names.push(value());
        else if (name === "--test-reporter-destination") paths.push(value());
        else if (arg === "--test-only") options.only = true;
        else if (arg === "--test-randomize") options.randomize = true;
        else if (name === "--test-random-seed") options.randomSeed = Number(value());
        else if (arg === "--test-force-exit") options.forceExit = true;
        else throw Error("unsupported test option " + arg);
      }
      destinations(names,paths);
      if (options.isolation && !["none","process"].includes(options.isolation)) {
        console.error("ibex: invalid value for --test-isolation");
        proc.exitCode = 9;
        return;
      }
    } catch (e) {
      console.error("ibex: " + e.message);
      proc.exitCode = e.code ? 1 : 2;
      return;
    }
    let format;
    try { format = await outputs(names,paths,load); }
    catch (err) { reportError(err); return; }
    let finish;
    if (options.isolation !== "none") {
      finish = ctx.beginTestSetup();
      try { setup(false); }
      catch (err) { finish(); format(); throw err; }
    }
    try {
      const stream = run(options,format,setup);
      if (finish) stream.once("end",finish).once("close",finish);
      stream.on("error",err => { format(); console.error(err); proc.exitCode = 1; }).resume();
    } catch (e) {
      format();
      finish?.();
      console.error("ibex: " + e.message);
      proc.exitCode = e.code ? 1 : 2;
    }
  };
}

// @ref LLP 0019.003#46-test-runner — the public reporters and CLI
// consume the same ordered events. Each destination owns its formatter.
function formatter(ctx, name, write) {
  const duration = n => String(Math.round((n || 0) * 1e6) / 1e6);
  const single = value => String(value).replace(/[\r\n]+/g," ");
  const reason = value => typeof value === "string" ? " " + single(value) : "";
  if (name === "junit") return junitOutput(ctx,write);
  if (name === "lcov") return (type,data) => {
    if (type === "test:coverage") write(lcovOutput(ctx,data.summary));
  };
  if (name === "tap") {
    write("TAP version 13\n");
    const escape = value => single(value).replace(/[\\#]/g,"\\$&");
    return (type,data) => {
      if (!type) return;
      const pad = "    ".repeat(data.nesting || 0);
      if (type === "test:stdout" || type === "test:stderr")
        return write(data.message.replace(/^(.+)$/gm,"# $1"));
      if (type === "test:diagnostic" || type === "test:log")
        return write(pad + "# " + String(data.message).replace(/\n/g,"\n"+pad+"# ") + "\n");
      if (type === "test:plan") return write(pad+"1.."+data.count+"\n");
      if (type === "test:start") return write(pad+"# Subtest: "+escape(data.name)+"\n");
      if (type !== "test:pass" && type !== "test:fail") return;
      const suffix = data.skip ? " # SKIP"+reason(data.skip) : data.todo ? " # TODO"+reason(data.todo) : "";
      write(pad + (type === "test:fail" ? "not ok " : "ok ") + data.testNumber + " - " + escape(data.name) + suffix + "\n");
      const {duration_ms,type:kind,error} = data.details;
      const lines = ["---","duration_ms: "+duration(duration_ms),"type: '"+kind+"'"];
      if (data.file) lines.push("location: "+JSON.stringify(data.file));
      if (error) {
        lines.push("failureType: "+JSON.stringify(error.failureType),"error: "+JSON.stringify(error.message));
        if (error.code) lines.push("code: "+JSON.stringify(error.code));
        if (error.stack) lines.push("stack: "+JSON.stringify(error.stack));
      }
      lines.push("...");
      write(lines.map(line=>pad+"  "+line+"\n").join(""));
    };
  }

  const failed = [];
  const dots = name === "dot";
  let pending, column = 0;
  function result(data,fail,indent) {
    const {skip,todo,expectFailure,details} = data;
    const cancelled = ["cancelledByParent","testTimeoutFailure","testAborted"].includes(details.error?.failureType);
    const marker = skip ? "﹣" : cancelled ? "◯" : fail ? todo ? "⚠" : "✖" : "✔";
    const suffix = skip ? " # " + (skip === true ? "SKIP" : single(skip)) :
      todo ? " # TODO" + reason(todo) : expectFailure ? " # EXPECTED FAILURE" : "";
    return indent + marker + " " + single(data.name) + " (" + duration(details.duration_ms) + "ms)" + suffix + "\n";
  }
  function failures() {
    if (!failed.length) return;
    write(dots ? "\nFailed tests:\n\n" : "\n✖ failing tests:\n");
    for (const data of failed) {
      const error = data.details.error;
      if (!dots && data.file) write("\ntest at " + ctx.modules["node:path"].relative(ctx.proc.cwd(),data.file) + "\n");
      write(result(data,true,""));
      if (error) write("  " + (error.stack || error.message).replace(/\n/g,"\n  ") + "\n");
    }
    failed.length = 0;
  }
  return (type,data) => {
    if (!type) {
      if (dots) write("\n");
      failures();
      return;
    }
    if (!dots) {
      if (type === "test:stdout" || type === "test:stderr") return write(data.message);
      const pad = "  ".repeat(data.nesting || 0);
      if (type === "test:diagnostic" || type === "test:log") return write(pad+"ℹ "+data.message+"\n");
      if (type === "test:start") {
        if (pending && pending.nesting < data.nesting)
          write("  ".repeat(pending.nesting)+"▶ "+single(pending.name)+"\n");
        pending = data;
        return;
      }
      if (type === "test:summary" && !data.file) return failures();
    }
    const fail = type === "test:fail";
    if (!fail && type !== "test:pass") return;
    pending = undefined;
    if (fail && (dots || (!data.todo && data.details.error?.failureType !== "subtestsFailed")))
      failed.push(data);
    if (!dots) return write(result(data,fail,"  ".repeat(data.nesting || 0)));
    write(fail ? "X" : ".");
    if (++column >= Math.max(20,ctx.proc.stdout.columns || 0)) {
      write("\n");
      column = 0;
    }
  };
}

// Write each completed top-level element as soon as its child counts
// are known. The stack holds just the open suites and their XML bodies.
function junitOutput(ctx,write) {
  const clean = value => String(value).replace(/[\x00-\x08\x0b\x0c\x0e-\x1f\ufffe\uffff]/g,"\ufffd");
  const text = value => clean(value).replace(/&/g,"&amp;").replace(/</g,"&lt;").replace(/]]>/g,"]]&gt;");
  const attr = value => text(value).replace(/"/g,"&quot;").replace(/\n/g,"&#10;").replace(/\r/g,"&#13;").replace(/\t/g,"&#9;");
  const stack = [];
  const hostname = attr(ctx.modules["node:os"].hostname());
  const frame = () => ({tests:0,failures:0,skipped:0,body:""});
  write('<?xml version="1.0" encoding="utf-8"?>\n');
  write("<testsuites>\n");
  function append(xml) {
    if (stack.length) stack[stack.length-1].body += xml;
    else write(xml);
  }
  return (type,data) => {
    if (!type) return write("</testsuites>\n");
    if (type === "test:start") {
      stack.push(frame());
      return;
    }
    const pad = "\t".repeat(1+(data.nesting || 0));
    if (type === "test:diagnostic" || type === "test:log")
      return append(pad+"<!-- "+clean(data.message).replace(/-(?=-)/g,"- ")+" -->\n");
    if (type !== "test:pass" && type !== "test:fail") return;
    const row = stack.pop() || frame();
    const parent = stack[stack.length-1];
    const {error,duration_ms = 0} = data.details;
    let attrs = ' name="'+attr(data.name)+'" time="'+(duration_ms/1000).toFixed(6)+'"';
    if (parent) {
      parent.tests++;
      if (type === "test:fail") parent.failures++;
      if (data.skip || data.todo) parent.skipped++;
    }
    if (row.tests) {
      attrs += ' disabled="0" errors="0" tests="'+row.tests+'" failures="'+row.failures+'" skipped="'+row.skipped+'"';
      attrs += ' timestamp="'+new Date(Date.now()-duration_ms).toISOString()+'" hostname="'+hostname+'"';
      return append(pad+"<testsuite"+attrs+">\n"+row.body+pad+"</testsuite>\n");
    }
    attrs += ' classname="'+attr(data.classname ?? "test")+'"';
    if (data.file) attrs += ' file="'+attr(data.file)+'"';
    if (data.skip || data.todo) row.body += pad+'\t<skipped type="'+(data.skip?"skipped":"todo")+
      '" message="'+attr(data.skip || data.todo)+'"/>\n';
    if (type === "test:fail") {
      const message = error?.message ?? "";
      attrs += ' failure="'+attr(message)+'"';
      row.body += pad+'\t<failure type="'+attr(error?.failureType || error?.code || "error")+
        '" message="'+attr(message.trim())+'">\n'+text(error?.stack || message)+"\n"+pad+"\t</failure>\n";
    }
    append(pad+"<testcase"+attrs+(row.body?">\n"+row.body+pad+"</testcase>\n":"/>\n"));
  };
}

function lcovOutput(ctx,summary) {
  const lines = ["TN:"];
  for (const file of summary.files) {
    lines.push("SF:"+ctx.modules["node:path"].relative(summary.workingDirectory,file.path));
    const names = file.functions.map((fn,i)=>fn.name || "anonymous_"+i);
    file.functions.forEach((fn,i)=>lines.push("FN:"+fn.line+","+names[i]));
    file.functions.forEach((fn,i)=>lines.push("FNDA:"+fn.count+","+names[i]));
    lines.push("FNF:"+file.totalFunctionCount,"FNH:"+file.coveredFunctionCount);
    file.branches.forEach((b,i)=>lines.push("BRDA:"+b.line+","+i+",0,"+b.count));
    lines.push("BRF:"+file.totalBranchCount,"BRH:"+file.coveredBranchCount);
    for (const row of file.lines.slice().sort((a,b)=>a.line-b.line)) lines.push("DA:"+row.line+","+row.count);
    lines.push("LH:"+file.coveredLineCount,"LF:"+file.totalLineCount,"end_of_record");
  }
  return lines.join("\n")+"\n";
}

function builtins(ctx) {
  const {Transform} = ctx.modules["node:stream"];
  class Reporter extends Transform {
    constructor(name,options) {
      super({...options,writableObjectMode:true});
      this.send = formatter(ctx,name,chunk=>this.push(chunk));
    }
    _transform({type,data},encoding,cb) {
      try { this.send(type,data); } catch (err) { return cb(err); }
      cb();
    }
    _flush(cb) {
      try { this.send(); } catch (err) { return cb(err); }
      cb();
    }
  }
  class SpecReporter extends Reporter { constructor(o) { super("spec",o); } }
  class LcovReporter extends Reporter { constructor(o) { super("lcov",o); } }
  async function* generate(name,source) {
    const chunks = [];
    const send = formatter(ctx,name,chunk=>chunks.push(chunk));
    for (const chunk of chunks) yield chunk;
    for await (const {type,data} of source) {
      chunks.length = 0;
      send(type,data);
      for (const chunk of chunks) yield chunk;
    }
    chunks.length = 0;
    send();
    for (const chunk of chunks) yield chunk;
  }
  return {
    dot:async function* dot(source) { for await (const chunk of generate("dot",source)) yield chunk; },
    junit:async function* junitReporter(source) { for await (const chunk of generate("junit",source)) yield chunk; },
    spec:function spec() { return new SpecReporter(arguments[0]); },
    tap:async function* tapReporter(source) { for await (const chunk of generate("tap",source)) yield chunk; },
    lcov:function lcov() { return new LcovReporter(arguments[0]); },
  };
}
