// @ref LLP 0019.003#41-file-io — opt-in node:sqlite, backed by the linked SQLite.
export function init(bridge, handle) {
  if (!bridge.sqliteOpen) return;
  const {proc, modules} = handle._ctx;
  Object.defineProperty(proc.versions, "sqlite", {
    value: bridge.sqliteInfo(0), enumerable: true, configurable: true,
  });
  // Discovery needs the name and version. Defer the classes and handle
  // registries in workers and programs that never import SQLite.
  let api;
  Object.defineProperty(modules, "node:sqlite", {enumerable:true, get() {
    return api ??= setup(bridge, handle._ctx);
  }});
}

function setup(bridge, {Buffer, fileURLToPath}) {
  const databases = new WeakMap(), statements = new WeakMap();
  // Some hosts disable finalizers. Explicit close and host teardown always
  // release every native statement owned by the connection.
  const cleanup = typeof FinalizationRegistry === "function" ?
    new FinalizationRegistry(([connection, id]) => {
      if (connection.id) bridge.sqliteClose(connection.id, id);
    }) : null;
  const token = {};
  function invalid(message) {
    throw Object.assign(new Error(message), {code: "ERR_INVALID_STATE"});
  }
  function type(name, expected) {
    throw Object.assign(new TypeError('The "' + name + '" argument must be ' + expected + '.'),
      {code: "ERR_INVALID_ARG_TYPE"});
  }
  function bool(name, value) {
    if (typeof value !== "boolean") type(name, "a boolean");
    return value;
  }
  function flag(opts, name, fallback) {
    const value = opts[name];
    return value === undefined ? fallback : bool("options." + name, value);
  }
  function settings(options, defaults) {
    if (!options || typeof options !== "object") type("options", "an object");
    return {
      readBigInts: flag(options, "readBigInts", defaults.readBigInts),
      returnArrays: flag(options, "returnArrays", defaults.returnArrays),
      allowBareNamedParameters: flag(options, "allowBareNamedParameters", defaults.allowBareNamedParameters),
      allowUnknownNamedParameters: flag(options, "allowUnknownNamedParameters", defaults.allowUnknownNamedParameters),
    };
  }
  function database(self) {
    const db = databases.get(self);
    if (!db?.id) invalid("database is not open");
    return db;
  }
  function statement(self) {
    const s = statements.get(self);
    if (!s?.connection.id) invalid("statement has been finalized");
    return s;
  }
  function value(v, index) {
    if (v === null || typeof v === "number" || typeof v === "string") return v;
    if (typeof v === "bigint") {
      if (v < -9223372036854775808n || v > 9223372036854775807n) {
        throw Object.assign(new TypeError("BigInt value is too large to bind."), {code: "ERR_INVALID_ARG_VALUE"});
      }
      return v;
    }
    if (ArrayBuffer.isView(v)) return new Uint8Array(v.buffer, v.byteOffset, v.byteLength);
    throw Object.assign(new TypeError("Provided value cannot be bound to SQLite parameter " + (index+1) + "."),
      {code: "ERR_INVALID_ARG_TYPE"});
  }

  // SQLite supplies the slots, including repeated names and gaps before ?NNN.
  // Complete user getters before borrowing the native statement.
  function start(self, args) {
    const s = statement(self), slots = s.slots;
    const values = new Array(slots.length).fill(null);
    const first = args[0];
    let pos = 0;
    if (first !== null && typeof first === "object" && !ArrayBuffer.isView(first)) {
      pos++;
      const bare = new Map();
      if (s.allowBareNamedParameters) {
        for (const name of slots) {
          if (!name) continue;
          const key = name.slice(1);
          if (bare.has(key)) invalid("Cannot create bare named parameter '" + key +
            "' because of conflicting names '" + bare.get(key) + "' and '" + name + "'.");
          bare.set(key, name);
        }
      }
      for (const key of Object.keys(first)) {
        let i = slots.indexOf(key);
        if (i < 0 && bare.has(key)) i = slots.indexOf(bare.get(key));
        if (i < 0) {
          if (s.allowUnknownNamedParameters) continue;
          invalid("Unknown named parameter '" + key + "'");
        }
        values[i] = value(first[key], i);
      }
    }
    for (let i = 0; pos < args.length; i++, pos++) {
      while (slots[i] && slots[i][0] !== "?") i++;
      values[i] = value(args[pos], i);
      if (i >= slots.length) break; // Let SQLite report SQLITE_RANGE.
    }
    statement(self);
    s.generation++;
    s.names = null;
    bridge.sqliteBind(s.db, s.id, values);
    return s;
  }

  function row(s) {
    const vals = bridge.sqliteNext(s.db, s.id, s.readBigInts);
    if (vals === undefined || s.returnArrays) return vals;
    // SQLite may have recompiled SELECT * on the first step after a schema change.
    if (!s.names) s.names = bridge.sqliteInfo(s.db, s.id, "names");
    const obj = Object.create(null);
    for (let i = 0; i < vals.length; i++) obj[s.names[i]] = vals[i];
    return obj;
  }
  function cursor(self, generation) {
    let done = false;
    function finish(s) {
      done = true;
      if (s && s.generation === generation) bridge.sqliteReset(s.db, s.id);
      return {__proto__:null, done:true, value:null};
    }
    return {
      [Symbol.iterator]() { return this; },
      toArray() { return Array.from(this); },
      next() {
        if (done) return finish();
        const s = statement(self);
        if (s.generation !== generation) invalid("iterator was invalidated");
        let value;
        try { value = row(s); }
        catch (e) { finish(s); throw e; }
        if (value === undefined) return finish();
        return {__proto__:null, done:false, value};
      },
      return() { return finish(done ? null : statement(self)); },
    };
  }

  class StatementSync {
    constructor(key, owner, options, result) {
      if (key !== token)
        throw Object.assign(new TypeError("Illegal constructor"), {code:"ERR_ILLEGAL_CONSTRUCTOR"});
      const {connection} = database(owner), id = result[0];
      statements.set(this, {...options, owner, connection, db:connection.id, id, slots:result.slice(1), generation:0});
      cleanup?.register(this, [connection, id]);
    }
    get sourceSQL() {
      const s = statement(this);
      return bridge.sqliteInfo(s.db, s.id, "source");
    }
    get expandedSQL() {
      const s = statement(this);
      return bridge.sqliteInfo(s.db, s.id, "expanded");
    }
    columns() {
      const s = statement(this), fields = bridge.sqliteInfo(s.db, s.id, "columns"), cols = [];
      for (let i=0; i<fields.length; i+=5) {
        cols.push({__proto__:null, column:fields[i+1], database:fields[i+2],
          name:fields[i], table:fields[i+3], type:fields[i+4]});
      }
      return cols;
    }
    setReadBigInts(v) { statement(this).readBigInts = bool("readBigInts", v); }
    setReturnArrays(v) { statement(this).returnArrays = bool("returnArrays", v); }
    setAllowBareNamedParameters(v) {
      statement(this).allowBareNamedParameters = bool("allowBareNamedParameters", v);
    }
    setAllowUnknownNamedParameters(v) {
      statement(this).allowUnknownNamedParameters = bool("enabled", v);
    }
    run(...args) {
      const s = start(this, args);
      const [changes,lastInsertRowid] = bridge.sqliteRun(s.db, s.id, s.readBigInts);
      return {changes, lastInsertRowid};
    }
    get(...args) {
      const s = start(this, args);
      try { return row(s); }
      finally { bridge.sqliteReset(s.db, s.id); }
    }
    all(...args) {
      const s = start(this, args), result = [];
      try {
        for (;;) {
          const r = row(s);
          if (r === undefined) return result;
          result.push(r);
        }
      } finally { bridge.sqliteReset(s.db, s.id); }
    }
    iterate(...args) { return cursor(this, start(this, args).generation); }
  }

  const limitKeys = ["length", "sqlLength", "column", "exprDepth", "compoundSelect",
    "vdbeOp", "functionArg", "attach", "likePatternLength", "variableNumber", "triggerDepth"];
  function limit(n, key) {
    if (n === Infinity && !key) return 2147483647;
    if (!Number.isInteger(n) || n > 2147483647 || n < -2147483648) {
      if (key) type("options.limits." + key, "an integer");
      throw Object.assign(new TypeError("Limit value must be a non-negative integer or Infinity."),
        {code:"ERR_INVALID_ARG_TYPE"});
    }
    if (n < 0) {
      const label = key ? 'The "options.limits.' + key + '" argument' : "Limit value";
      throw Object.assign(new RangeError(label + " must be non-negative."), {code:"ERR_OUT_OF_RANGE"});
    }
    return n;
  }
  function initialLimits(options) {
    if (options === undefined) return [];
    if (!options || typeof options !== "object") type("options.limits", "an object");
    const limits = [];
    for (const key of limitKeys) {
      const n = options[key];
      if (n !== undefined) limits.push([key, limit(n, key)]);
    }
    return limits;
  }
  function limitsFor(self) {
    const limits = {};
    for (const key of limitKeys) {
      Object.defineProperty(limits, key, {
        enumerable:true,
        get() { return bridge.sqliteConfig(database(self).id, key); },
        set(n) { bridge.sqliteConfig(database(self).id, key, limit(n)); },
      });
    }
    return limits;
  }

  function DatabaseSync(path, options = {}) {
    if (!new.target) throw Object.assign(new TypeError("Cannot call constructor without " +
      "\x60new\x60"), {code: "ERR_CONSTRUCT_CALL_REQUIRED"});
    if (path instanceof Uint8Array) path = Buffer.from(path).toString();
    if (typeof URL === "function" && path instanceof URL) {
      if (path.protocol !== "file:") throw Object.assign(new TypeError("The URL must be of scheme file:"),
        {code:"ERR_INVALID_URL_SCHEME"});
      // Validate decoded paths but keep SQLite URI options such as mode=ro.
      if (fileURLToPath(path).includes("\0")) type("path", "a string, Uint8Array, or URL without null bytes");
      path = path.href;
    }
    if (typeof path !== "string" || path.includes("\0"))
      type("path", "a string, Uint8Array, or URL without null bytes");
    const defaults = settings(options, {readBigInts:false, returnArrays:false,
      allowBareNamedParameters:true, allowUnknownNamedParameters:false});
    const timeout = options.timeout === undefined ? 0 : options.timeout;
    if (!Number.isInteger(timeout)) type("options.timeout", "an integer");
    databases.set(this, {
      id:0, path, defaults, timeout:Math.max(0, timeout),
      allowExtension:flag(options,"allowExtension",false),
      initial:initialLimits(options.limits),
      defensive:flag(options,"defensive",true),
      readOnly:flag(options,"readOnly",false),
      foreignKeys:flag(options,"enableForeignKeyConstraints",true),
      doubleQuotes:flag(options,"enableDoubleQuotedStringLiterals",false),
    });
    this[Symbol.for("sqlite-type")] = "node:sqlite";
    if (flag(options, "open", true)) this.open();
  }
  class DatabaseMethods {
    get isOpen() { return databases.get(this).id !== 0; }
    get limits() {
      const db = database(this);
      return db.limits || (db.limits = limitsFor(this));
    }
    enableDefensive(active) {
      bridge.sqliteConfig(database(this).id, "defensive", Number(bool("active", active)));
    }
    enableLoadExtension(allow) {
      const db = database(this);
      if (!bool("allow", allow)) return;
      if (!db.allowExtension) invalid("Cannot enable extension loading because it was disabled at database creation.");
      invalid("SQLite extension loading is unavailable");
    }
    get isTransaction() { return bridge.sqliteInfo(database(this).id, 0, "transaction"); }
    location(dbName = "main") {
      const db = database(this);
      if (typeof dbName !== "string") type("dbName","a string");
      return bridge.sqliteInfo(db.id, 0, "location:" + dbName);
    }
    open() {
      const db = databases.get(this);
      if (db.id) invalid("database is already open");
      db.id = bridge.sqliteOpen(db.path, db.readOnly, db.foreignKeys, db.doubleQuotes, db.timeout, db.defensive);
      // Native IDs may be reused by a fresh process restoring a snapshot.
      // Share a revocable handle with the statements and their finalizers.
      db.connection = {id:db.id};
      cleanup?.register(this, [db.connection, 0], this);
      for (const [key, value] of db.initial) bridge.sqliteConfig(db.id, key, value);
    }
    close() {
      const db = database(this);
      bridge.sqliteClose(db.id);
      db.connection.id = 0;
      db.id = 0;
      cleanup?.unregister(this);
    }
    [Symbol.dispose]() { if (this.isOpen) this.close(); }
    exec(sql) {
      const db = database(this);
      if (typeof sql !== "string") type("sql","a string");
      bridge.sqliteExec(db.id, sql);
    }
    prepare(sql, options = {}) {
      const db = database(this);
      if (typeof sql !== "string") type("sql","a string");
      const opts = settings(options, db.defaults);
      return new StatementSync(token, this, opts, bridge.sqlitePrepare(db.id, sql));
    }
  }
  DatabaseSync.prototype = DatabaseMethods.prototype;
  DatabaseSync.prototype.constructor = DatabaseSync;
  return { DatabaseSync, StatementSync };
}
