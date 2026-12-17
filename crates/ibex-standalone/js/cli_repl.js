// @ref LLP 0019.003#63-script-contexts — only the native file runner
// supplies a script compiler. Construct the interactive API on first use.
export function init() {
  return function createRepl(ctx,vm,prepare,preview,members) {
    const {modules,proc,pathResolve,pathToFileURL} = ctx;
    const {Interface} = modules["node:readline"];
    const {inspect} = modules["node:util"];
    const Module = modules["node:module"];
    const fs = modules["node:fs"];
    const sessions = new WeakMap();
    const REPL_MODE_STRICT = Symbol("repl-strict"), REPL_MODE_SLOPPY = Symbol("repl-sloppy");
    const link = globalThis.__ibex_link_source;
    class Recoverable extends SyntaxError {
      constructor(err) { super(); this.err = err; }
    }
    function writer(value) {
      const o = writer.options;
      const colors = this?.useColors || o.colors;
      if (this?.context && value !== null && (typeof value === "object" || typeof value === "function")) {
        const text = preview(this.context,value,[o.depth === null ? Infinity : o.depth + 1,
          !!colors,o.maxArrayLength ?? Infinity,o.maxStringLength ?? Infinity,o.breakLength,o.numericSeparator]);
        if (text !== undefined) return text;
      }
      return inspect(value,{...o,colors});
    }
    writer.options = {...inspect.defaultOptions,showProxy:true};
    function isValidSyntax(code) {
      try { prepare(String(code)); return true; } catch { return false; }
    }
    function compile(code, filename, mode, session) {
      const text = code.trim();
      // Prefer an object expression only when the entire input parses as one.
      if (text.startsWith("{") && text.endsWith("}") && isValidSyntax("(" + text + ")"))
        code = "(" + text + ")";
      const names = session ? Object.getOwnPropertyNames(session.cells).join(",") : "";
      const [body,kind] = prepare(code,names);
      const strict = mode === REPL_MODE_STRICT ? '"use strict";void 0;\n' : "";
      return [new vm.Script(strict + body,{filename}),kind];
    }
    function evaluate(server, code, context, filename, done) {
      if (!code.trim()) return done(null);
      let program;
      try {
        program = compile(code,filename,server.replMode,sessions.get(server));
      } catch (err) {
        const incomplete = /EOF|end of input|Unterminated (?:template|comment)/i.test(err.message)
          || /(?:[=+*/%:,.&|?<>-]|\b(?:function|class|const|let|var|if|else|try|catch|finally))\s*$/.test(code);
        return done(incomplete ? new Recoverable(err) : err);
      }
      const [script,kind] = program;
      let result;
      try {
        result = context === globalThis ? script.runInThisContext() : script.runInContext(context);
        if (kind !== "script") {
          if (!sessions.has(server)) {
            const url = pathToFileURL(pathResolve(proc.cwd(),"repl")).href;
            const init = new vm.Script("({define:Object.defineProperties,cells:Object.create(null)})");
            const env = context === globalThis ? init.runInThisContext() : init.runInContext(context);
            env.load = (name,options) => link.importFile(url,name,options);
            sessions.set(server,env);
          }
          result = result(sessions.get(server));
        }
      } catch (err) {
        return report(server,err);
      }
      if (kind === "async") {
        server._waiting = true;
        Promise.resolve(result).then(
          value => done(null,value),
          err => report(server,err),
        );
      } else done(null,result);
    }

    function prompt(server) {
      server._waiting = false;
      if (server.closed || server._closing) return;
      server.displayPrompt();
      if (server._draining) return;
      server._draining = true;
      try {
        while (!server._waiting && !server._closing && server._pendingLines.length)
          accept(server,server._pendingLines.shift());
      } finally { server._draining = false; }
      if (server._eof && !server._waiting) server.close();
    }
    function report(server,err) {
      server.clearBufferedCommand();
      server.lastError = err;
      const text = err && typeof err.message === "string"
        ? (err.name || "Error") + ": " + err.message.trim() : server.writer(err);
      server.output.write("Uncaught " + text + "\n");
      prompt(server);
    }
    function accept(server,line,loaded = false) {
      if (server.closed || server._closing) return;
      if (server._waiting) {
        server._pendingLines.push(line);
        return;
      }
      const match = !loaded && /^\s*\.([^\d\s][^\s]*)\s*(.*)$/.exec(line);
      if (match) {
        const command = server.commands[match[1]];
        if (command) return command.action.call(server,match[2].trim());
        if (!server._buffer) {
          server.output.write("Invalid REPL keyword\n");
          return server.displayPrompt();
        }
      }
      if (line || server._buffer) for (const part of line.split("\n")) server.lines.push(part);
      const code = server._buffer + line + "\n";
      const run = server.eval;
      run(code,server.context,"REPL" + ++server._id,function done(err,value) {
        if (err instanceof Recoverable) {
          server._buffer = code;
          return prompt(server);
        }
        if (err) return report(server,err);
        server.clearBufferedCommand();
        if (arguments.length > 1 && !(server.ignoreUndefined && value === undefined)) {
          server.last = value;
          server.output.write(server.writer(value) + "\n");
        }
        prompt(server);
      });
    }
    function commands(server) {
      const add = (key,help,action) => server.defineCommand(key,{help,action});
      function cancel() { server.clearBufferedCommand(); server.displayPrompt(); }
      add("break","Sometimes you get stuck, this gets you out",cancel);
      add("clear","Break, and also clear the local context",() => {
        if (!server.useGlobal) {
          server.output.write("Clearing context...\n");
          server.resetContext();
        }
        cancel();
      });
      add("exit","Exit the REPL",() => server.close());
      add("help","Print this help message",() => {
        const names = Object.keys(server.commands).sort();
        const width = Math.max(server.terminal ? 6 : 0,...names.map(n => n.length)) + 3;
        for (const key of names) {
          const help = server.commands[key].help;
          server.output.write("." + (help ? key.padEnd(width) + help : key) + "\n");
        }
        server.output.write("\nPress Ctrl+C to abort current expression, Ctrl+D to exit the REPL\n");
        server.displayPrompt();
      });
      add("save","Save all evaluated commands in this REPL session to a file",name => {
        if (!name) server.output.write('The "file" argument must be specified\n');
        else try {
          fs.writeFileSync(name,server.lines.join("\n"));
          server.output.write("Session saved to: " + name + "\n");
        } catch { server.output.write("Failed to save: " + name + "\n"); }
        server.displayPrompt();
      });
      add("load","Load JS from a file into the REPL session",name => {
        let code;
        if (!name) server.output.write('The "file" argument must be specified\n');
        else try {
          if (!fs.statSync(name).isFile())
            server.output.write("Failed to load: " + name + " is not a valid file\n");
          else code = fs.readFileSync(name,"utf8");
        } catch { server.output.write("Failed to load: " + name + "\n"); }
        if (code !== undefined) {
          server.clearBufferedCommand();
          if (server.terminal) server.output.write(code + "\n");
          return accept(server,code,true);
        }
        server.displayPrompt();
      });
    }

    function REPLServer(options, stream, evaluator, useGlobal, ignoreUndefined, mode) {
      if (!(this instanceof REPLServer))
        return new REPLServer(options,stream,evaluator,useGlobal,ignoreUndefined,mode);
      const opts = options && typeof options === "object" ? options :
        {prompt:options,input:stream?.stdin || stream,output:stream?.stdout || stream,
          eval:evaluator,useGlobal,ignoreUndefined,replMode:mode};
      if (opts.breakEvalOnSigint && opts.eval)
        throw Object.assign(new TypeError('Cannot specify both "breakEvalOnSigint" and "eval" for REPL'),
          {code:"ERR_INVALID_REPL_EVAL_CONFIG"});
      const input = opts.input || proc.stdin, output = opts.output || proc.stdout;
      this.useGlobal = !!opts.useGlobal;
      this.useColors = opts.useColors ?? !!output.isTTY;
      this.ignoreUndefined = !!opts.ignoreUndefined;
      this.replMode = opts.replMode || REPL_MODE_SLOPPY;
      this.breakEvalOnSigint = !!opts.breakEvalOnSigint;
      this.writer = opts.writer || writer;
      this.eval = opts.eval || ((...args) => evaluate(this,...args));
      this.commands = Object.create(null);
      this._id = 0;
      this._pendingLines = [];
      this._buffer = "";
      this._initialPrompt = opts.prompt ?? "> ";
      this._customCompleter = opts.completer;
      Interface.call(this,{...opts,input,output,prompt:this._initialPrompt,
        completer:this.complete.bind(this)});
      this.resetContext();
      commands(this);
      this.on("line", line => accept(this,line));
      this.once("close",() => this.emit("exit"));
      this.on("SIGINT",() => {
        if (!this._buffer && !this.line && this._interrupted) return this.close();
        this._interrupted = !this.line && !this._buffer;
        this.clearLine();
        this.clearBufferedCommand();
        this.displayPrompt();
      });
      this.displayPrompt();
    }
    Object.setPrototypeOf(REPLServer,Interface);
    const proto = REPLServer.prototype;
    Object.setPrototypeOf(proto,Interface.prototype);

    proto.close = function close() {
      if (this._closing || this.closed) return;
      if (this._waiting) { this._eof = true; return; }
      this._closing = true;
      proc.nextTick(() => Interface.prototype.close.call(this));
    };

    proto.createContext = function createContext() {
      const context = this.useGlobal ? globalThis : vm.createContext(vm.constants.DONT_CONTEXTIFY);
      const base = pathResolve(proc.cwd(),"repl");
      const mod = new Module("<repl>");
      mod.paths = Module._nodeModulePaths(base);
      const bind = (key,value) => Object.defineProperty(context,key,{value,writable:true,configurable:true});
      if (!this.useGlobal) {
        bind("console",new modules["node:console"].Console(this.output));
        for (const name of ["process","Buffer","URL","URLSearchParams","TextEncoder","TextDecoder"]) {
          if (name in globalThis) bind(name,globalThis[name]);
        }
        context.global = context;
        for (const name of ["clearImmediate","setImmediate","clearInterval","clearTimeout","setInterval",
             "setTimeout","queueMicrotask","structuredClone","atob","btoa","performance","fetch","crypto",
             "navigator","sessionStorage"]) {
          if (name in globalThis) context[name] = globalThis[name];
        }
        for (const name of Object.keys(globalThis)) {
          if (name.startsWith("__ibex") || name in context) continue;
          const d = Object.getOwnPropertyDescriptor(globalThis,name);
          if (d && "value" in d) context[name] = d.value;
        }
      }
      bind("module",mod);
      bind("require",Module.createRequire(base));
      for (const name of Module.builtinModules) {
        if (name.includes("/") || name.includes(":") || name.startsWith("_") || name in context) continue;
        Object.defineProperty(context,name,{configurable:true,
          get:() => proc.getBuiltinModule(name),set:v => bind(name,v)});
      }
      return context;
    };
    proto.resetContext = function resetContext() {
      this.context = this.createContext();
      sessions.delete(this);
      this.lines = [];
      this.last = this.lastError = undefined;
      this.underscoreAssigned = this.underscoreErrAssigned = false;
      const bind = (name,prop,flag) => Object.defineProperty(this.context,name,{configurable:true,
        get:() => this[prop],
        set:value => {
          if (!this[flag]) this.output.write("Expression assignment to " + name +
            " now disabled.\n");
          this[flag] = true;
          Object.defineProperty(this.context,name,{value,writable:true,configurable:true});
        }});
      bind("_","last","underscoreAssigned");
      bind("_error","lastError","underscoreErrAssigned");
      this.emit("reset",this.context);
      return this.context;
    };
    proto.defineCommand = function defineCommand(key,cmd) {
      const command = typeof cmd === "function" ? {action:cmd} : cmd;
      if (typeof command?.action !== "function")
        throw Object.assign(new TypeError("Expected a command action"),{code:"ERR_INVALID_ARG_TYPE"});
      this.commands[key] = command;
    };
    proto.clearBufferedCommand = function clearBufferedCommand() { this._buffer = ""; };
    proto.setPrompt = function setPrompt(text) {
      this._initialPrompt = text;
      Interface.prototype.setPrompt.call(this,text);
    };
    proto.displayPrompt = function displayPrompt(preserveCursor) {
      Interface.prototype.setPrompt.call(this,this._buffer ? "| " : this._initialPrompt);
      this.prompt(preserveCursor);
    };
    const builtinModules = Module.builtinModules.filter(n => !n.startsWith("_"));
    const prefixed = builtinModules.map(n => n.startsWith("node:") ? n : "node:" + n);
    function suggestions(server,line) {
      const spec = /\b(?:import|require)\s*\(\s*['"\x60]([^'"\x60]*)$/.exec(line)?.[1];
      if (spec !== undefined) {
        const packages = new Set();
        for (const dir of Module._nodeModulePaths(proc.cwd())) {
          try {
            for (const name of fs.readdirSync(dir)) if (!name.startsWith(".")) packages.add(name);
          } catch {}
        }
        const hits = [];
        for (const group of [prefixed,builtinModules.filter(n => !n.startsWith("node:")),[...packages]]) {
          const names = group.filter(n => n.startsWith(spec)).sort();
          if (!names.length) continue;
          if (hits.length) hits.push("");
          for (const name of names) hits.push(name);
        }
        return [hits,spec];
      }
      const prefix = line.trimStart();
      if (/^\.[\w$]*$/.test(prefix))
        return [Object.keys(server.commands).map(n => "." + n).filter(n => n.startsWith(prefix)).sort(),prefix];
      if (prefix && !/^[a-zA-Z_$][\w$]*(?:\.[\w$]*)*$/.test(prefix)) return [[],prefix];
      const parts = prefix.split(".");
      const tail = parts.pop(), owner = prefix.slice(0,prefix.length - tail.length);
      const cells = sessions.get(server)?.cells;
      const vars = cells ? Object.getOwnPropertyNames(cells) : [];
      const lexical = vars.includes(parts[0]);
      const names = parts.length
        ? members(server.context,lexical ? cells : server.context,parts,lexical)
        : [...new Set([...vars,...Object.getOwnPropertyNames(server.context)])];
      return [names.filter(n => n.startsWith(tail)).map(n => owner + n).sort(),prefix];
    }
    proto.complete = function complete(line,callback) {
      const custom = this._customCompleter;
      if (custom?.length === 2) return custom.call(this,line,callback);
      let result;
      try { result = custom ? custom.call(this,line) : suggestions(this,line); }
      catch (e) { return callback(e); }
      callback(null,result);
    };
    function start(...args) { return new REPLServer(...args); }
    const api = {start,writer,REPLServer,REPL_MODE_SLOPPY,REPL_MODE_STRICT,Recoverable,isValidSyntax};
    Object.defineProperty(api,"builtinModules",{value:builtinModules,configurable:true});
    return api;
  };
}
