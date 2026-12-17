// @ref LLP 0019.003#46-test-runner — registering the built-in must not
// install process listeners or activate promise context in ordinary programs.
export function init(host, handle) {
  const ctx = handle._ctx;
  host.installMocks(ctx);
  let api;
  Object.defineProperty(ctx.modules, "node:test", {
    enumerable:true, get() { return api ??= createTests(ctx); }
  });
}

// Runner deadlines must keep running while the application clock is stopped.
const {setTimeout,clearTimeout} = globalThis;
function createTests(ctx) {
  // @ref LLP 0019.003#46-test-runner — keep one public module identity.
  // Each run in this process owns its registration tree, including calls
  // made through references saved before the run began.
  const {AsyncLocalStorage} = ctx.modules["node:async_hooks"];
  const runs = new AsyncLocalStorage();
  const assertions = new Map();
  const settings = {
    resolve:file => file && file + ".snapshot",
    serializers:[value => JSON.stringify(value,null,2)]
  };
  // A timer can throw while another stream also has active tests.
  // Dispatch through the submitting run before looking up its test.
  let listeners = 0;
  const onError = err => runner().onError(err);
  function listen() {
    if (++listeners === 1) ctx.proc.on("uncaughtException",onError);
    return () => {
      if (--listeners === 0) ctx.proc.removeListener("uncaughtException",onError);
    };
  }
  const direct = createRunner(ctx,ctx.testOptions(),assertions,settings,listen);
  const runner = () => runs.getStore() ?? direct;
  ctx.collectTests = (config,output,prepare) => {
    const local = createRunner(ctx,config,assertions,settings,listen,output);
    const release = listen();
    return runs.run(local,()=>local.collect(prepare)).finally(release);
  };
  function entry(suite) {
    const make = opts => (...args) => runner().register(suite,opts,args);
    const fn = make({});
    for (const key of ["skip","todo","only","expectFailure"]) fn[key] = make({[key]:true});
    return fn;
  }
  const test = entry(false), describe = entry(true);
  for (const key of ["before","beforeEach","afterEach","after"])
    test[key] = (fn,opts) => runner().hook(key,fn,opts);
  return Object.assign(test,{test,it:test,describe,suite:describe,run:ctx.runTests,
    getTestContext:() => runner().context(),mock:ctx.mockTracker(),
    snapshot:direct.snapshot,
    assert:{register(name,fn) { runner().assertion(name,fn); }}
  });
}

function createRunner(ctx,config,customAssertions,settings,listen,output) {
  const {modules,proc} = ctx;
  const {AsyncLocalStorage} = modules["node:async_hooks"];
  const store = new AsyncLocalStorage();
  const active = new Set();
  const hooks = () => ({before:[],beforeEach:[],afterEach:[],after:[]});
  const root = {name:"<root>",fullName:"<root>",hooks:hooks(),children:[],limit:1,depth:-1};
  let file = proc.argv[1];
  const pending = [];
  const now = () => modules["node:perf_hooks"].performance.now();
  const current = () => store.getStore() ?? root;
  const failure = (type, message) => Object.assign(new Error(message), {code:"ERR_TEST_FAILURE",failureType:type});

  function typeError(name, type, value) {
    const desc = modules["node:util"].inspect(value);
    const kind = name.includes(".") ? "property" : "argument";
    return Object.assign(new TypeError('The "' + name + '" ' + kind + ' must be of type ' + type +
      '. Received type ' + typeof value + ' (' + desc + ')'), {code:"ERR_INVALID_ARG_TYPE"});
  }
  function number(name, value, lower, upper, whole) {
    if (typeof value !== "number") throw typeError(name,"number",value);
    if (!(value >= lower && value <= upper) || (whole && !Number.isInteger(value)))
      throw Object.assign(new RangeError('The value of "' + name + '" is out of range'),{code:"ERR_OUT_OF_RANGE"});
  }
  function validate(options) {
    const {timeout,concurrency,signal} = options;
    if (timeout != null && timeout !== Infinity) number("options.timeout",timeout,0,2147483647,false);
    if (concurrency != null && typeof concurrency !== "boolean") number("options.concurrency",concurrency,1,4294967295,true);
    if (signal != null && !(signal instanceof AbortSignal)) throw typeError("options.signal","AbortSignal",signal);
    if (options.plan != null) number("options.plan",options.plan,0,Number.MAX_SAFE_INTEGER,true);
  }
  function recordError(node, err, kind = "testCodeFailure") {
    if (node.error || node.finished) return;
    const message = err?.message || String(err);
    node.error = failure(err?.failureType || kind, message);
    node.error.stack = err?.stack || message;
    node.passed = false;
  }
  function cancel(node, reason, kind = "cancelledByParent") {
    if (node.finished || node.cancelled) return;
    node.cancelled = true;
    recordError(node,reason,kind);
    node.interrupt.reject(node.error);
    node.controller.abort(node.error);
    // A timeout can fire after the body returned, while it is
    // waiting for a running child. Never start the queued children.
    node.queue.length = 0;
    for (const child of node.children) {
      if (child.finished) continue;
      cancel(child,"test did not finish before its parent and was cancelled");
      if (!child.running) child.done.resolve();
    }
  }
  function count(node) {
    node.actual++;
    if (node.actual === node.plan) node.met?.resolve();
  }
  const snapshots = createSnapshots(ctx,settings,typeError);
  function assertions(node) {
    const result = Object.create(null);
    // @ref LLP 0019.003#33-assertions — t.assert retains both equality modes.
    const entries = new Map(Object.entries(modules["node:assert"]));
    entries.set("snapshot",snapshots.snapshot);
    entries.set("fileSnapshot",snapshots.fileSnapshot);
    for (const [name, fn] of customAssertions) entries.set(name, fn);
    for (const [name,fn] of entries) {
      if (name === "Assert" || name === "AssertionError" || name === "strict" || typeof fn !== "function") continue;
      result[name] = (...args) => {
        count(node);
        return fn.apply(node.context,args);
      };
    }
    return result;
  }

  // A test and all of its callbacks share this one context, including
  // across the host's between-turn weak reference checkpoints.
  let stateOf;
  class SuiteContext {
    #node;
    static { stateOf = context => context.#node; }
    constructor(node) { this.#node = node; }
    get name() { return stateOf(this).name; }
    get fullName() { return stateOf(this).fullName; }
    get filePath() { return stateOf(this).file; }
    get signal() { return stateOf(this).controller.signal; }
    get passed() { return stateOf(this).passed; }
    get attempt() { return 0; }
    diagnostic(message, options) {
      stateOf(this).messages.push({message:String(message),level:options?.level ?? "info"});
    }
    log(...args) { this.diagnostic(modules["node:util"].format(...args)); }
  }
  class TestContext extends SuiteContext {
    get error() { return stateOf(this).error; }
    get tags() { return stateOf(this).tags; }
    get workerId() { return config.workerId; }
    get mock() { return stateOf(this).tracker ??= ctx.mockTracker(); }
    get assert() {
      const node = stateOf(this);
      return node.assertions ??= assertions(node);
    }
    plan(n, options = {}) {
      number("count",n,0,Number.MAX_SAFE_INTEGER,true);
      if (!options || typeof options !== "object") throw typeError("options","object",options);
      const wait = options.wait;
      if (wait !== undefined && typeof wait !== "boolean" && typeof wait !== "number")
        throw Object.assign(new TypeError('The "options.wait" property must be one of type boolean or number. Received type ' +
          typeof wait), {code:"ERR_INVALID_ARG_TYPE"});
      const node = stateOf(this);
      if (node.plan != null) throw failure("planMismatch","Test plan already set");
      node.plan = n;
      node.wait = wait;
    }
    skip(reason) { stateOf(this).skip = reason || true; }
    todo(reason) { stateOf(this).todo = reason || true; }
    runOnly(value) { stateOf(this).runOnly = !!value; }
    test(...args) { return register(stateOf(this),false,{},args); }
    before(fn,opts) { hook(stateOf(this),"before",fn,opts); }
    after(fn,opts) { hook(stateOf(this),"after",fn,opts); }
    beforeEach(fn,opts) { hook(stateOf(this),"beforeEach",fn,opts); }
    afterEach(fn,opts) { hook(stateOf(this),"afterEach",fn,opts); }
    waitFor(fn, options = {}) {
      if (typeof fn !== "function") throw typeError("condition","function",fn);
      if (!options || typeof options !== "object") throw typeError("options","object",options);
      const {interval = 50, timeout = 1000} = options;
      if (typeof interval !== "number") throw typeError("options.interval","number",interval);
      if (typeof timeout !== "number") throw typeError("options.timeout","number",timeout);
      const signal = this.signal;
      return new Promise((resolve,reject) => {
        let last, retry, done = false;
        const timer = setTimeout(() => finish(reject,Object.assign(new Error("waitFor() timed out"),{cause:last})),timeout);
        const abort = () => finish(reject,signal.reason);
        function finish(settle,value) {
          if (done) return;
          done = true;
          clearTimeout(timer);
          if (retry) clearTimeout(retry);
          signal.removeEventListener("abort",abort);
          settle(value);
        }
        async function poll() {
          try { finish(resolve,await fn()); }
          catch (err) {
            last = err;
            if (!done) retry = setTimeout(poll,interval);
          }
        }
        if (signal.aborted) return abort();
        signal.addEventListener("abort",abort,{once:true});
        poll();
      });
    }
  }
  function setup(node, suite) {
    node.controller = new AbortController();
    node.context = suite ? new SuiteContext(node) : new TestContext(node);
    node.messages = [];
    node.passed = false;
    node.error = null;
    node.actual = 0;
    node.queue = [];
    node.draw = ctx.testDraw(config.seed);
    node.started = 0;
    node.busy = 0;
    node.interrupt = Promise.withResolvers();
    // A cancellation between callbacks should be observed by the next step.
    node.interrupt.promise.catch(() => {});
  }
  setup(root,true);
  root.file = file;

  // Suite declarations collect tests eagerly. Hooks run in the registering
  // scope, but receive the current test's context as their argument.
  function invoke(scope, target, fn) {
    return store.run(scope, () => {
      const t = target.context;
      if (fn.length < 2) return fn.call(t,t);
      const callback = Promise.withResolvers();
      let called = false;
      function done(err) {
        if (called) recordError(target, failure("multipleCallbackInvocations","callback invoked multiple times"));
        called = true;
        if (err) callback.reject(err);
        else callback.resolve();
      }
      const result = fn.call(t,t,done);
      if (result && typeof result.then === "function") {
        Promise.resolve(result).catch(() => {});
        throw failure("callbackAndPromisePresent","passed a callback but also returned a Promise");
      }
      return callback.promise;
    });
  }
  function hook(node,kind,fn,options = {}) {
    if (typeof fn !== "function") throw typeError("fn","function",fn);
    validate(options);
    if (kind === "before" && node.running && !node.suite) {
      const result = invoke(node,node,fn);
      if (result?.then) node.setupTasks.push(Promise.resolve(result).catch(e => recordError(node,e,"hookFailed")));
    } else {
      const index = node.hooks[kind].push({fn,options}) - 1;
      if (node === root && kind === "before")
        pending.push(runHooks(root,root,kind,false,index));
    }
    schedule();
  }
  async function runHooks(scope,target,kind,cleanup = false,from = 0) {
    for (const {fn,options} of scope.hooks[kind].slice(from)) {
      let timer;
      try {
        const waits = [invoke(scope,target,fn)];
        if (!target.cancelled) waits.push(target.interrupt.promise);
        if (options.timeout && options.timeout !== Infinity) {
          waits.push(new Promise((_,reject) => {
            timer = setTimeout(() => reject(failure("testTimeoutFailure","hook timed out")),options.timeout);
          }));
        }
        await Promise.race(waits);
      } catch (e) {
        recordError(target,e,"hookFailed");
        if (!cleanup) break;
      } finally { if (timer) clearTimeout(timer); }
    }
  }
  function lineage(node) {
    const scopes = [];
    for (let parent = node.parent; parent; parent = parent.parent) scopes.push(parent);
    return scopes;
  }
  function matches(node) {
    return config.match.some(p => p.test(node.fullName) || p.test(node.name));
  }
  function containsMatch(node) {
    return matches(node) || node.children.some(containsMatch);
  }
  function selected(node) {
    const focus = node.parent.runOnly ?? (config.only || root.hasOnly);
    node.focus = node.only || node.parent.focus;
    if (focus && !node.focus && !node.hasOnly) return false;
    if (config.skip?.some(p => p.test(node.fullName) || p.test(node.name))) return false;
    node.matched = !config.match?.length || node.parent.matched || matches(node);
    return node.matched || node.children.some(containsMatch);
  }
  async function checkPlan(node) {
    if (node.plan == null) return;
    let timer;
    if (node.actual < node.plan && node.wait && !node.error) {
      node.met = Promise.withResolvers();
      if (typeof node.wait === "number") timer = setTimeout(node.met.resolve,node.wait);
      try { await Promise.race([node.met.promise,node.interrupt.promise]); }
      finally { if (timer) clearTimeout(timer); }
    }
    if (node.plan !== node.actual)
      recordError(node,failure("planMismatch","plan expected " + node.plan + " assertions but received " + node.actual));
  }

  function pump(parent) {
    while (parent.queue.length && parent.busy < parent.limit) {
      const child = parent.draw ? parent.queue.splice(parent.draw(parent.queue.length),1)[0] : parent.queue.shift();
      child.order = parent.started++;
      parent.busy++;
      execute(child).catch(e => recordError(child,e)).then(() => {
        child.finished = true;
        parent.busy--;
        child.done.resolve();
        pump(parent);
      });
    }
  }
  function enqueue(node) {
    node.parent.queue.push(node);
    // A randomized draw includes siblings declared in the same turn.
    if (node.parent.draw && node.parent !== root) Promise.resolve().then(()=>pump(node.parent));
    else pump(node.parent);
  }
  async function execute(node) {
    if (!selected(node)) { node.hidden = true; return; }
    if (node.skip) { node.passed = true; return; }
    const start = now();
    node.running = true;
    active.add(node);
    const scopes = lineage(node);
    const opts = node.options;
    const abort = () => cancel(node,opts.signal.reason || "test aborted","testAborted");
    let timer;
    if (opts.signal?.aborted) abort();
    else opts.signal?.addEventListener("abort",abort,{once:true});
    if (node.timeout > 0 && node.timeout !== Infinity) {
      timer = setTimeout(() => cancel(node,"test timed out after " + node.timeout + "ms","testTimeoutFailure"),node.timeout);
    }
    try {
      if (node.suite) {
        if (node.build) await Promise.race([node.build,node.interrupt.promise]);
        if (!node.error) await runHooks(node,node,"before");
        if (!node.error) {
          node.queue.push(...node.children);
          pump(node);
        }
      } else {
        for (let i = scopes.length - 1; i >= 0 && !node.error; --i) {
          if (scopes[i].hooks.beforeEach.length) await runHooks(scopes[i],node,"beforeEach");
        }
        if (!node.error) {
          const result = invoke(node,node,node.fn);
          // Even a synchronous body can queue an assertion in a reaction.
          if (result?.then || node.plan != null) await Promise.race([result,node.interrupt.promise]);
          if (node.setupTasks.length) await Promise.race([Promise.all(node.setupTasks),node.interrupt.promise]);
          await checkPlan(node);
        }
      }
    } catch (err) { recordError(node,err); }

    if (node.error) {
      for (const child of node.children) {
        if (!child.finished && !child.passed) {
          cancel(child,"test did not finish before its parent and was cancelled");
          if (!child.running) child.done.resolve();
        }
      }
    }
    await Promise.all(node.children.map(c => c.done.promise));
    const failed = node.children.filter(c => c.error && !c.todo);
    if (failed.length) recordError(node, failure("subtestsFailed",failed.length + " subtests failed"));
    if (opts.expectFailure && !node.cancelled) {
      if (node.error) node.error = null;
      else recordError(node, failure("expectedFailure","test was expected to fail but passed"));
    }
    node.passed = !node.error;
    if (!node.suite) for (const scope of scopes) {
      if (scope.hooks.afterEach.length) await runHooks(scope,node,"afterEach",true);
    }
    await runHooks(node,node,"after",true);
    active.delete(node);
    if (timer) clearTimeout(timer);
    opts.signal?.removeEventListener("abort",abort);
    node.controller.abort();
    node.tracker?.reset();
    node.duration = now() - start;
  }

  function result(node) {
    const {name,suite,skip,todo,cancelled,duration,messages,tags,error,file} = node;
    const children = node.children.filter(c => !c.hidden);
    if (node.draw) children.sort((a,b)=>(a.order ?? Infinity)-(b.order ?? Infinity));
    return {name,suite,skip,todo,cancelled,duration,messages,tags,file,
      expectFailure:node.options.expectFailure,
      error:error && {message:error.message,stack:error.stack,code:error.code,failureType:error.failureType},
      children:children.map(result)};
  }
  let scheduled = false, afterIndex = 0, emitted = 0;
  let report = output;
  function onIdle() {
    // A promise by itself is not a live handle.
    for (const node of active) cancel(node,"Promise resolution is still pending but the event loop has already resolved");
    if (scheduled && !active.size) cancel(root,"test hook never settled");
    // Explicit reporters may still have an asynchronous flush. Give
    // their streams EOF while this host can still run promise jobs.
    if (ctx.directReports && !scheduled && !active.size) report.end();
  }
  function onError(err) {
    const node = current();
    if (!active.has(node)) throw err;
    recordError(node,err,"uncaughtException");
    node.interrupt.reject(err);
  }
  function schedule() {
    if (output) return;
    // A preload can install hooks before any file registers a test.
    // Root teardown must wait for the entry or the last test child.
    if (ctx.testSetup && !root.children.length) {
      ctx.testSetup.resume = schedule;
      return;
    }
    if (!report) {
      report = ctx.testReport(config);
      const release = listen();
      proc.on("beforeExit",onIdle);
      proc.on("exit", () => {
        proc.removeListener("beforeExit",onIdle);
        release();
        if (scheduled || active.size) proc.exitCode = 1;
        report.end();
      });
    }
    if (scheduled) return;
    scheduled = true;
    Promise.resolve().then(drain).catch(err => {
      proc.exitCode = 1;
      console.error(err);
    });
  }
  async function drain() {
    const first = emitted;
    // Async suite declarations can register further suites. Finish the
    // whole tree before applying name filters or running test bodies.
    for (const task of pending) await task;
    pending.length = 0;
    if (root.draw && root.children.length > emitted) {
      const waiting = root.children.splice(emitted);
      for (const node of ctx.testOrder(waiting,root.draw)) root.children.push(node);
    }
    const setupError = root.error;
    while (emitted < root.children.length) {
      const child = root.children[emitted++];
      if (setupError) {
        child.hidden = !selected(child);
        recordError(child,setupError,"hookFailed");
        child.finished = true;
        child.done.resolve();
        continue;
      }
      enqueue(child);
      await child.done.promise;
    }
    if (afterIndex < root.hooks.after.length) {
      const from = afterIndex;
      afterIndex = root.hooks.after.length;
      await runHooks(root,root,"after",true,from);
    }
    try { snapshots.flush(); }
    catch (err) { recordError(root,err); }
    scheduled = false;
    if (emitted < root.children.length || afterIndex < root.hooks.after.length) schedule();
    for (let i = first; i < emitted; i++) {
      const child = root.children[i];
      if (!child.hidden) report.add(result(child));
    }
    if (root.error && (!setupError || !root.children.length)) {
      if (output) report.add({name:root.name,file,error:root.error});
      else { proc.exitCode = 1; console.error(root.error.stack || root.error.message); }
    }
    if (config.forceExit && !output && !scheduled) {
      await report.end();
      proc.exit(proc.exitCode ?? 0);
    }
  }

  function register(parent,suite,overrides,args) {
    let [name,opts,fn] = args;
    if (typeof name !== "string") { fn = opts; opts = name; name = undefined; }
    if (typeof opts === "function") { fn = opts; opts = {}; }
    opts = {...opts,...overrides};
    validate(opts);
    if (fn != null && typeof fn !== "function") throw typeError("fn","function",fn);
    if (parent.finished) throw failure("parentAlreadyFinished","cannot create a test after its parent has finished");
    name ||= fn?.name || "<anonymous>";
    const fullName = parent === root ? name : parent.fullName + " > " + name;
    const limit = opts.concurrency === true ? Infinity : opts.concurrency === false ? 1 : opts.concurrency ?? parent.limit;
    const node = {name,fullName,fn:fn || (()=>{}),options:opts,suite,parent,limit,depth:parent.depth+1,
      file:parent === root ? file : parent.file,
      children:[],hooks:hooks(),setupTasks:[],done:Promise.withResolvers(),
      tags:[...(parent.tags || []),...(opts.tags || [])],timeout:opts.timeout ?? parent.timeout ?? config.timeout,
      only:opts.only,skip:opts.skip,todo:opts.todo,plan:opts.plan};
    setup(node,suite);
    parent.children.push(node);
    if (node.only) for (let scope = parent; scope; scope = scope.parent) scope.hasOnly = true;
    if (suite && !node.skip) {
      try {
        const value = store.run(node, () => node.fn.call(node.context,node.context));
        if (value?.then) node.build = Promise.resolve(value).catch(e => recordError(node,e));
        if (output && node.build) pending.push(node.build);
      } catch (e) { recordError(node,e); }
    }
    if (parent === root) schedule();
    else if (!parent.suite) {
      count(parent);
      enqueue(node);
    }
    return node.done.promise;
  }

  async function collect(prepare) {
    scheduled = true;
    proc.on("beforeExit",onIdle);
    try {
      const files = await prepare();
      for (const [index,path] of files.entries()) {
        file = path;
        const before = root.children.length;
        const name = modules["node:path"].relative(proc.cwd(),path);
        try { await ctx.loadTestFile(path,index === 0); }
        catch (error) {
          register(root,false,{},[name,()=>{throw error;}]);
          continue;
        }
        // A file of top-level assertions is itself a test.
        if (root.children.length === before) register(root,false,{},[name]);
      }
      await drain();
    } finally {
      proc.removeListener("beforeExit",onIdle);
    }
  }
  return {
    collect,onError,snapshot:snapshots.api,
    register:(suite,opts,args) => register(current(),suite,opts,args),
    hook:(key,fn,opts) => hook(current(),key,fn,opts),
    context:() => store.getStore()?.context,
    assertion(name,fn) {
      if (typeof name !== "string") throw typeError("name","string",name);
      if (typeof fn !== "function") throw typeError("fn","function",fn);
      customAssertions.set(name,fn);
    }
  };
}

// @ref LLP 0019.003#46-test-runner — treat the template literals in a
// snapshot as stored text. Never evaluate the file or its interpolations.
function parseSnapshots(text) {
  const records = new Map();
  let pos = 0;
  function take(token) {
    if (!text.startsWith(token,pos)) throw new Error("Malformed snapshot file");
    pos += token.length;
  }
  function literal() {
    take("`");
    const start = pos;
    while (pos < text.length) {
      const ch = text[pos++];
      if (ch === "`") return text.slice(start,pos-1);
      if (ch === "\\") pos++;
    }
    throw new Error("Malformed snapshot file");
  }
  while (pos < text.length) {
    if (/\s/.test(text[pos])) { pos++; continue; }
    take("exports[");
    const key = literal();
    take("] = ");
    const value = literal();
    take(";");
    records.set(key,value);
  }
  if (!records.size) throw new Error("Malformed snapshot file");
  return records;
}

function createSnapshots(ctx, settings, typeError) {
  const fs = ctx.modules["node:fs"], path = ctx.modules["node:path"];
  const files = new Map();
  const hint = " Missing snapshots can be generated by rerunning the command with the --test-update-snapshots flag.";
  const invalid = (message,details) => Object.assign(new Error("Invalid state: " + message),
    {code:"ERR_INVALID_STATE"},details);

  function serializers(list,name) {
    if (!Array.isArray(list)) {
      const kind = name.includes(".") ? "property" : "argument";
      throw Object.assign(new TypeError('The "' + name + '" ' + kind + ' must be an instance of Array'),
        {code:"ERR_INVALID_ARG_TYPE"});
    }
    for (let i = 0; i < list.length; i++)
      if (typeof list[i] !== "function") throw typeError(name + "[" + i + "]","function",list[i]);
    return list;
  }

  function serialize(input,options = {}) {
    if (!options || typeof options !== "object" || Array.isArray(options))
      throw typeError("options","object",options);
    const list = options.serializers === undefined ? settings.serializers :
      serializers(options.serializers,"options.serializers");
    try {
      let value = input;
      for (const transform of list) value = transform(value);
      return String(value);
    } catch (cause) {
      throw invalid("The provided serializers did not generate a string.",{input,cause});
    }
  }

  function read(filename, grouped) {
    try {
      const text = fs.readFileSync(filename,"utf8");
      // A template literal folds CR and CRLF into LF. Individual files
      // preserve the stored text, including line endings.
      return grouped ? parseSnapshots(text.replace(/\r\n?/g,"\n")) : text;
    } catch (cause) {
      throw invalid("Cannot read snapshot file '" + filename + "'." + (cause.code === "ENOENT" ? hint : ""),
        {filename,cause});
    }
  }
  function write(filename,text) {
    try {
      fs.mkdirSync(path.dirname(filename),{recursive:true});
      fs.writeFileSync(filename,text);
    } catch (cause) {
      throw invalid("Cannot write snapshot file '" + filename + "'.",{filename,cause});
    }
  }

  function fileSnapshot(input,filename,options) {
    if (typeof filename !== "string") throw typeError("path","string",filename);
    const actual = serialize(input,options);
    if (ctx.updateSnapshots) write(filename,actual);
    else ctx.modules["node:assert"].strictEqual(actual,read(filename,false));
  }
  function snapshot(input,options) {
    const value = serialize(input,options);
    const actual = "\n" + value.replace(/\\|`|\$\{/g,"\\$&") + "\n";
    let file = files.get(this.filePath);
    if (!file) {
      const filename = settings.resolve(this.filePath);
      if (typeof filename !== "string" || !filename)
        throw invalid("Invalid snapshot filename.",{filename});
      file = {filename,counts:new Map(),records:ctx.updateSnapshots ? new Map() : read(filename,true)};
      files.set(this.filePath,file);
    }
    const count = (file.counts.get(this.fullName) || 0) + 1;
    file.counts.set(this.fullName,count);
    const id = this.fullName + " " + String(count);
    const key = JSON.stringify(id).slice(1,-1).replace(/`|\$\{/g,"\\$&");
    if (ctx.updateSnapshots) {
      file.records.set(key,actual);
      file.dirty = true;
    } else {
      if (!file.records.has(key))
        throw invalid("Snapshot '" + id + "' not found in '" + file.filename + "'." + hint,
          {snapshot:id,filename:file.filename});
      ctx.modules["node:assert"].strictEqual(actual,file.records.get(key));
    }
  }
  function flush() {
    for (const file of files.values()) {
      if (!file.dirty) continue;
      const entries = Array.from(file.records.keys()).sort().map(key =>
        "exports[`" + key + "`] = `" + file.records.get(key) + "`;\n");
      write(file.filename,entries.join("\n"));
      file.dirty = false;
    }
  }

  const api = {
    __proto__:null,
    setDefaultSnapshotSerializers(list) { settings.serializers = serializers(list,"serializers"); },
    setResolveSnapshotPath(fn) {
      if (typeof fn !== "function") throw typeError("fn","function",fn);
      settings.resolve = fn;
    }
  };
  return {api,snapshot,fileSnapshot,flush};
}
