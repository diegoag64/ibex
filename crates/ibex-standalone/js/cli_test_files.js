// @ref LLP 0019.003#46-test-runner — fork the current executable. Results
// cross the IPC channel and never depend on parsing application output.
export function init(host, handle) {
  const ctx = handle._ctx;
  const {proc,modules} = ctx;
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
    if (!proc.send || !proc.env.IBEX_TEST_OPTIONS) return {};
    const opts = JSON.parse(proc.env.IBEX_TEST_OPTIONS);
    return {...opts,match:patterns(opts.match),skip:patterns(opts.skip),child:true};
  };

  function reporter(format, stream) {
    const start = now();
    const tap = format === "tap";
    const counts = {__proto__:null,tests:0,failed:0,passed:0,cancelled:0,skipped:0,todo:0,topLevel:0,suites:0};
    let serial = 0, success = true, ended = false;
    const write = str => { if (format) proc.stdout.write(str + "\n"); };
    function send(type,data) {
      if (!stream) return;
      stream.emit(type,data);
      stream.push({type,data});
    }
    function diagnostic(message,nesting = 0,level = "info") {
      send("test:diagnostic",{message,nesting,level});
      write((tap ? "# " : "  ".repeat(nesting) + "ℹ ") + message);
    }
    if (tap) write("TAP version 13");
    function visit(node, nesting, testNumber, parentId) {
      const {name,file,suite,error,todo,skip,cancelled,expectFailure} = node;
      const children = node.children || [];
      const label = name.replace(/[\r\n]+/g," ");
      const prefix = (tap ? "    " : "  ").repeat(nesting);
      const type = suite ? "suite" : "test";
      const info = {name,file,nesting,testId:++serial,parentId,tags:node.tags || [],entryFile:file};
      send("test:enqueue",{...info,type});
      send("test:dequeue",{...info,type});
      send("test:start",info);
      if (tap) write(prefix + "# Subtest: " + label);
      else if (children.length) write(prefix + "▶ " + label);
      for (let i = 0; i < children.length; ++i) visit(children[i],nesting+1,i+1,info.testId);
      const details = {type,duration_ms:node.duration || 0};
      if (error) details.error = Object.assign(new Error(error.message),error);
      const data = {...info,testNumber,details};
      if (skip) data.skip = skip;
      if (todo) data.todo = todo;
      if (expectFailure) data.expectFailure = true;
      send("test:complete",{...data,details:{...details,passed:!error}});
      send(error ? "test:fail" : "test:pass",data);
      if (suite) counts.suites++;
      else {
        counts.tests++;
        if (skip) counts.skipped++;
        else if (todo) counts.todo++;
        else if (cancelled) counts.cancelled++;
        else if (error) counts.failed++;
        else counts.passed++;
      }
      if (error && !todo) {
        success = false;
        if (format) proc.exitCode = 1;
      }
      const reason = value => typeof value === "string" ? " " + value.replace(/[\r\n]/g," ") : "";
      if (tap) {
        if (children.length) write(prefix + "    1.." + children.length);
        write(prefix + (error ? "not ok " : "ok ") + testNumber + " - " + label +
          (skip ? " # SKIP" + reason(skip) : todo ? " # TODO" + reason(todo) : ""));
        write(prefix + "  ---");
        write(prefix + "  duration_ms: " + time(node.duration));
        write(prefix + "  type: '" + type + "'");
        if (error) {
          write(prefix + "  failureType: " + JSON.stringify(error.failureType));
          write(prefix + "  error: " + JSON.stringify(error.message));
        }
        write(prefix + "  ...");
      } else if (format) {
        const marker = skip ? "﹣" : cancelled ? "◯" : error ? todo ? "⚠" : "✖" : "✔";
        const suffix = skip ? " # " + (skip === true ? "SKIP" : skip) :
          todo ? " # TODO" + reason(todo) : expectFailure ? " # EXPECTED FAILURE" : "";
        write(prefix + marker + " " + label + " (" + time(node.duration) + "ms)" + suffix);
        if (error) write(prefix + "  " + (error.stack || error.message));
      }
      for (const msg of node.messages || []) diagnostic(msg.message,nesting,msg.level);
    }
    return {
      add(node) { visit(node,0,++counts.topLevel,0); },
      output(file,kind,message) {
        send("test:" + kind,{file,entryFile:file,message});
        if (!format) return;
        if (tap) proc.stdout.write(message.replace(/^(.+)$/gm,"# $1"));
        else proc[kind].write(message);
      },
      end() {
        if (ended) return;
        ended = true;
        const duration_ms = now() - start;
        if (tap) write("1.." + counts.topLevel);
        send("test:plan",{nesting:0,count:counts.topLevel});
        for (const [key,value] of Object.entries({tests:counts.tests,suites:counts.suites,
          pass:counts.passed,fail:counts.failed,cancelled:counts.cancelled,skipped:counts.skipped,
          todo:counts.todo,duration_ms:time(duration_ms)})) diagnostic(key + " " + value);
        send("test:summary",{success,counts,duration_ms});
        stream?.push(null);
      }
    };
  }
  ctx.testReport = () => {
    if (!ctx.testOptions().child) return reporter("spec");
    return {
      add(node) {
        if (node.error && !node.todo) proc.exitCode = 1;
        proc.send({cmd:token,node});
      },
      end() {}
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

  function run(options = {}, format, setup) {
    if (ctx.testOptions().child) throw new Error("Cannot run tests recursively in a test process");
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
    const stream = new modules["node:stream"].Readable({objectMode:true,read() {}});
    const selected = () => setup && proc.argv.length > 1 ? proc.argv.slice(1) : options.files;
    const match = patterns(options.testNamePatterns), skip = patterns(options.testSkipPatterns);
    const config = {only:options.only,timeout:options.timeout,match,skip};
    if (isolation === "none") {
      if (options.env != null)
        throw Object.assign(new TypeError("options.env is not supported with isolation='none'"),{code:"ERR_INVALID_ARG_VALUE"});
      if (!ctx.loadTestFile)
        throw Object.assign(new Error("In-process tests require a native source file"),{code:"ERR_NOT_IMPLEMENTED"});
      // @ref LLP 0019.003#46-test-runner — start setup inside the new
      // registration scope, so preloaded hooks apply to all files.
      config.workerId = 1;
      proc.env.NODE_TEST_WORKER_ID = "1";
      void modules["node:test"];
      const output = reporter(format,stream);
      async function prepare() {
        await setup?.(true);
        const cwd = path.resolve(options.cwd || proc.cwd());
        const files = selected();
        if (!setup && Array.isArray(files)) return files.map(file=>path.resolve(cwd,file));
        return discover(cwd,files);
      }
      proc.nextTick(() => {
        const task = ctx.collectTests(config,output,prepare)
          .then(()=>output.end(),err=>stream.destroy(err));
        if (format) handle.watchEntry(task);
      });
      return stream;
    }
    const cwd = path.resolve(options.cwd || proc.cwd());
    const files = discover(cwd,selected());
    const output = reporter(format,stream);
    const shared = {...config,match:match.map(String),skip:skip.map(String)};
    let cursor = 0;
    async function worker(workerId) {
      while (cursor < files.length) {
        const file = files[cursor++];
        const name = path.relative(cwd,file);
        const start = now();
        const env = {...proc.env,...options.env,NODE_TEST_CONTEXT:"child-v8",
          NODE_TEST_WORKER_ID:String(workerId),IBEX_TEST_OPTIONS:JSON.stringify({...shared,workerId})};
        await new Promise(resolve => {
          let child, error, received = 0, failed = false;
          function finish(code,signal) {
            if (!received || ((code !== 0 || signal) && !failed)) {
              const problem = code !== 0 || signal || error;
              output.add({name,file,duration:now()-start,error:problem && {
                message:error?.message || "test failed",code:"ERR_TEST_FAILURE",
                failureType:"testCodeFailure",exitCode:code,signal
              }});
            }
            resolve();
          }
          try {
            child = modules["node:child_process"].fork(file,options.argv || [],{
              cwd,env,execArgv:options.execArgv || proc.execArgv,silent:true,signal:options.signal
            });
          } catch (err) { error = err; finish(1); return; }
          child.on("error",err => { error = err; });
          child.on("internalMessage",msg => {
            if (msg.cmd !== token) return;
            received++;
            if (msg.node.error && !msg.node.todo) failed = true;
            output.add(msg.node);
          });
          child.stdout.setEncoding("utf8").on("data",data => output.output(file,"stdout",data));
          child.stderr.setEncoding("utf8").on("data",data => output.output(file,"stderr",data));
          child.on("close",finish);
          child.stdin.end();
        });
      }
    }
    proc.nextTick(() => {
      const tasks = [];
      for (let i = 0; i < Math.min(files.length,limit); i++) tasks.push(worker(i+1));
      Promise.all(tasks).then(() => output.end(),err => stream.destroy(err));
    });
    return stream;
  }
  ctx.runTests = options => run(options);

  ctx.testCLI = (args,execArgv,setup) => {
    const testNamePatterns = [], testSkipPatterns = [];
    const options = {execArgv,testNamePatterns,testSkipPatterns};
    let format = "spec";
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
        else if (name === "--test-isolation") options.isolation = value();
        else if (name === "--test-reporter") format = value();
        else if (arg === "--test-only") options.only = true;
        else throw Error("unsupported test option " + arg);
      }
      if (format !== "spec" && format !== "tap") throw Error("unsupported test reporter " + format);
      if (options.isolation && !["none","process"].includes(options.isolation)) {
        console.error("ibex: invalid value for --test-isolation");
        proc.exitCode = 9;
        return;
      }
    } catch (e) {
      console.error("ibex: " + e.message);
      proc.exitCode = 2;
      return;
    }
    let finish;
    if (options.isolation !== "none") {
      finish = ctx.beginTestSetup();
      try { setup(false); }
      catch (err) { finish(); throw err; }
    }
    try {
      const stream = run(options,format,setup);
      if (finish) stream.once("end",finish).once("close",finish);
      stream.on("error",err => { console.error(err); proc.exitCode = 1; }).resume();
    } catch (e) {
      finish?.();
      console.error("ibex: " + e.message);
      proc.exitCode = 2;
    }
  };
}
