// @ref LLP 0019.003#49-performance-timeline — augment the Web performance
// object before lockdown. Clients cache the unbound markResourceTiming method.
export function init(lockdown,host) {
  const clock = globalThis.performance;
  // Keep the timeline behind a getter during lockdown. Web Core rejects
  // dispatch on frozen EventTargets. The CLI installs its setter afterwards.
  function publish(name,value,enumerable) {
    const descriptor = lockdown ? {get:() => value} : {value,writable:true};
    Object.defineProperty(globalThis,name,{...descriptor,enumerable,configurable:true});
  }
  if (lockdown) publish("performance",clock,true);
  const token = {};
  const marks = new Map();
  const observers = new Set();
  const types = Object.freeze(["dns","function","gc","mark","measure","resource"]);
  const clone = globalThis.structuredClone;
  const nodeTiming = Object.freeze({
    name:"node",entryType:"node",startTime:0,nodeStart:0,bootstrapComplete:clock.now(),
    get duration() { return clock.now(); },
    get loopStart() { return host.loopStartMs(); },
    get idleTime() { return host.idleTimeNs() / 1e6; },
  });
  let entries = [], secondary = [], resourceLimit = 250, resourceCount = 0;
  const invalid = message => Object.assign(new TypeError(message),{code:"ERR_INVALID_ARG_TYPE"});
  function string(x) {
    if (typeof x === "symbol") throw new TypeError("Cannot convert a Symbol value to a string");
    return String(x);
  }
  function stamp(n) {
    if (typeof n !== "number") throw invalid("Expected a number");
    if (!(n >= 0)) throw Object.assign(new RangeError("Timestamp must be non-negative"),{code:"ERR_OUT_OF_RANGE"});
    return n;
  }
  function point(value) {
    if (typeof value === "number") return stamp(value);
    const name = string(value);
    if (marks.has(name)) return marks.get(name);
    if (Object.hasOwn(nodeTiming,name) && typeof nodeTiming[name] === "number") return nodeTiming[name];
    throw new DOMException('The "' + name + '" performance mark has not been set', "SyntaxError");
  }
  function tagged(cls) {
    Object.defineProperty(cls.prototype,Symbol.toStringTag,{value:cls.name,configurable:true});
    publish(cls.name,cls,false);
  }
  class PerformanceEntry {
    constructor(key,data) {
      if (key !== token) throw Object.assign(new TypeError("Illegal constructor"),{code:"ERR_ILLEGAL_CONSTRUCTOR"});
      for (const name of Object.keys(data))
        Object.defineProperty(this,name,{value:data[name],enumerable:data.entryType !== "function"});
    }
    toJSON() {
      if (this.entryType !== "function") return {...this};
      const {name,entryType,startTime,duration,detail} = this;
      return {name,entryType,startTime,duration,detail};
    }
  }
  class PerformanceMark extends PerformanceEntry {
    constructor(name,options) {
      super(token,{name:string(name),entryType:"mark",
        startTime:options?.startTime === undefined ? clock.now() : stamp(options.startTime),
        duration:0,detail:copyDetail(options)});
    }
  }
  class PerformanceMeasure extends PerformanceEntry {}
  class PerformanceResourceTiming extends PerformanceEntry {}
  function copyDetail(options) {
    if (options?.detail == null) return null;
    return clone(options.detail);
  }
  function select(list,name,type) {
    return list.filter(e => (name === undefined || e.name === name) && (type === undefined || e.entryType === type))
      .sort((a,b) => a.startTime - b.startTime);
  }
  function required(name) {
    throw Object.assign(new TypeError('The "' + name + '" argument must be specified'),{code:"ERR_MISSING_ARGS"});
  }
  class PerformanceObserverEntryList {
    #entries;
    constructor(key,list) {
      if (key !== token) throw Object.assign(new TypeError("Illegal constructor"),{code:"ERR_ILLEGAL_CONSTRUCTOR"});
      this.#entries = list;
    }
    getEntries() { return this.#entries.slice(); }
    getEntriesByName(name,type) { return select(this.#entries,string(name),type); }
    getEntriesByType(type) { return select(this.#entries,undefined,string(type)); }
  }
  class PerformanceObserver {
    static get supportedEntryTypes() { return types; }
    constructor(callback) {
      if (typeof callback !== "function") throw invalid("Expected a callback");
      this._callback = callback;
      this._types = new Set();
      this._pending = [];
    }
    observe(options) {
      if (!options || typeof options !== "object") throw invalid("Expected observer options");
      const {type,entryTypes,buffered} = options;
      if (type === undefined && entryTypes === undefined)
        throw Object.assign(new TypeError("Expected type or entryTypes"),{code:"ERR_MISSING_ARGS"});
      const mode = type === undefined ? "multiple" : "single";
      if ((type !== undefined && entryTypes !== undefined) || (this._mode && this._mode !== mode))
        throw new DOMException("Cannot mix entryTypes and type","InvalidModificationError");
      this._mode = mode;
      if (mode === "multiple") {
        if (!Array.isArray(entryTypes)) throw invalid("Expected an array of entry types");
        this._types = new Set(entryTypes.filter(t => types.includes(t)));
      } else if (types.includes(type)) {
        this._types.add(type);
        if (buffered) for (const entry of select(entries,undefined,type)) this._enqueue(entry);
      }
      if (this._types.size) observers.add(this);
      else observers.delete(this);
    }
    disconnect() {
      this._types.clear();
      this._mode = undefined;
      this._pending.length = 0;
      observers.delete(this);
    }
    takeRecords() { return this._pending.splice(0); }
    _enqueue(entry) {
      if (!this._types.has(entry.entryType)) return;
      this._pending.push(entry);
      if (this._scheduled) {
        if (entry.entryType !== "gc") this._scheduled.ref();
        return;
      }
      this._scheduled = setImmediate(() => {
        this._scheduled = undefined;
        const list = select(this.takeRecords());
        if (list.length) this._callback(new PerformanceObserverEntryList(token,list),this,{droppedEntriesCount:0});
      });
      if (entry.entryType === "gc") this._scheduled.unref();
    }
  }
  for (const cls of [PerformanceEntry,PerformanceMark,PerformanceMeasure,PerformanceResourceTiming,
    PerformanceObserver,PerformanceObserverEntryList]) tagged(cls);

  // @ref LLP 0019.003#49-performance-timeline — DNS and explicit GC
  // entries go directly to observers without growing the timeline.
  host.dnsTiming = () => startTiming("dns");
  host.gcTiming = () => startTiming("gc");
  function startTiming(entryType) {
    if (!observers.size) return;
    const startTime = clock.now();
    return (name,detail) => {
      const entry = new PerformanceEntry(token,{
        name,entryType,startTime,duration:clock.now()-startTime,detail,
      });
      for (const observer of observers) observer._enqueue(entry);
    };
  }
  host.gcConstants = Object.freeze({
    NODE_PERFORMANCE_GC_MAJOR:4, NODE_PERFORMANCE_GC_MINOR:1,
    NODE_PERFORMANCE_GC_MINOR_MARK_SWEEP:2, NODE_PERFORMANCE_GC_INCREMENTAL:8,
    NODE_PERFORMANCE_GC_WEAKCB:16, NODE_PERFORMANCE_GC_FLAGS_NO:0,
    NODE_PERFORMANCE_GC_FLAGS_CONSTRUCT_RETAINED:2, NODE_PERFORMANCE_GC_FLAGS_FORCED:4,
    NODE_PERFORMANCE_GC_FLAGS_SYNCHRONOUS_PHANTOM_PROCESSING:8,
    NODE_PERFORMANCE_GC_FLAGS_ALL_AVAILABLE_GARBAGE:16,
    NODE_PERFORMANCE_GC_FLAGS_ALL_EXTERNAL_MEMORY:32,
    NODE_PERFORMANCE_GC_FLAGS_SCHEDULE_IDLE:64,
  });
  function record(entry) {
    for (const observer of observers) observer._enqueue(entry);
    if (entry.entryType === "resource") {
      if (resourceCount >= resourceLimit || secondary.length) {
        secondary.push(entry);
        if (secondary.length === 1) setImmediate(flushOverflow);
        return entry;
      }
      resourceCount++;
    }
    entries.push(entry);
    return entry;
  }
  function flushOverflow() {
    // A listener may resize or clear the buffer before we admit pending entries.
    if (resourceCount >= resourceLimit) clock.dispatchEvent(new Event("resourcetimingbufferfull"));
    for (const entry of secondary) {
      if (resourceCount >= resourceLimit) break;
      resourceCount++;
      entries.push(entry);
    }
    secondary = [];
  }
  function clear(type,name) {
    if (name !== undefined) name = string(name);
    entries = entries.filter(e => {
      if (e.entryType !== type || (name !== undefined && e.name !== name)) return true;
      if (type === "resource") resourceCount--;
      return false;
    });
    if (type === "mark") {
      if (name === undefined) marks.clear();
      else marks.delete(name);
    }
  }

  function eventLoopUtilization(first,second) {
    const start = nodeTiming.loopStart;
    if (start < 0) return {idle:0,active:0,utilization:0};
    let idle,active;
    if (second) {
      idle = first.idle - second.idle;
      active = first.active - second.active;
    } else {
      idle = nodeTiming.idleTime;
      active = Math.max(0,clock.now() - start - idle);
      if (first) { idle -= first.idle; active -= first.active; }
    }
    return {idle,active,utilization:active / (active + idle)};
  }
  function timerify(fn,options = {}) {
    if (typeof fn !== "function") throw invalid('The "fn" argument must be of type function');
    if (!options || typeof options !== "object") throw invalid("Expected timerify options");
    const {histogram} = options;
    if (histogram !== undefined && !host.isRecordableHistogram(histogram))
      throw invalid("Expected a RecordableHistogram");
    function wrapped(...args) {
      const startTime = clock.now();
      function complete() {
        const duration = clock.now() - startTime;
        if (histogram) histogram.record(Math.max(1,Math.floor(duration * 1e6)));
        if (!observers.size) return;
        const entry = new PerformanceEntry(token,{
          name:fn.name,entryType:"function",startTime,duration,detail:args,
        });
        Object.assign(entry,args);
        for (const observer of observers) observer._enqueue(entry);
      }
      const result = new.target ? Reflect.construct(fn,args,new.target === wrapped ? fn : new.target)
                                : Reflect.apply(fn,this,args);
      if (result && typeof result.finally === "function") return result.finally(complete);
      complete();
      return result;
    }
    return Object.defineProperties(wrapped,{
      name:{value:"timerified " + fn.name,configurable:true},
      length:{value:fn.length,configurable:true},
    });
  }
  const methods = {
    eventLoopUtilization, timerify,
    getEntries() { return select(entries); },
    getEntriesByName(name,type) {
      if (!arguments.length) required("name");
      return select(entries,string(name),type);
    },
    getEntriesByType(type) {
      if (!arguments.length) required("type");
      return select(entries,undefined,string(type));
    },
    mark(name,options) {
      if (!arguments.length) required("name");
      const entry = new PerformanceMark(name,options);
      marks.set(entry.name,entry.startTime);
      return record(entry);
    },
    measure(name,from,to) {
      if (!arguments.length) required("name");
      const opts = from && typeof from === "object" ? from : null;
      let start = opts ? opts.start : from;
      let end = opts ? opts.end : to;
      const duration = opts?.duration;
      if (opts && ((to !== undefined && Object.keys(opts).length) ||
          (duration !== undefined && (start === undefined) === (end === undefined))))
        throw new TypeError("Invalid start, end and duration combination");
      if (start !== undefined) start = point(start);
      if (end !== undefined) end = point(end);
      if (duration !== undefined) {
        stamp(duration);
        if (end === undefined) end = start + duration;
        else start = end - duration;
      }
      start ??= 0;
      end ??= clock.now();
      return record(new PerformanceMeasure(token,{name:string(name),entryType:"measure",
        startTime:start,duration:end-start,detail:copyDetail(opts)}));
    },
    clearMarks(name) { clear("mark",name); },
    clearMeasures(name) { clear("measure",name); },
    clearResourceTimings(name) { clear("resource",name); },
    setResourceTimingBufferSize(maxSize) {
      if (typeof maxSize === "bigint" || typeof maxSize === "symbol")
        throw invalid("maxSize is a " + (typeof maxSize === "bigint" ? "BigInt" : "Symbol") +
          " and cannot be converted to a number.");
      resourceLimit = Number(maxSize) >>> 0;
    },
    markResourceTiming(info,url,initiatorType,global,cacheMode,bodyInfo,responseStatus,deliveryType = "") {
      const conn = info.finalConnectionTimingInfo;
      const transferSize = cacheMode === "local" ? 0 : cacheMode === "validated" ? 300 : info.encodedBodySize + 300;
      return record(new PerformanceResourceTiming(token,{
        name:url,entryType:"resource",startTime:info.startTime,duration:info.endTime-info.startTime,
        initiatorType,nextHopProtocol:conn?.ALPNNegotiatedProtocol,workerStart:info.finalServiceWorkerStartTime,
        redirectStart:info.redirectStartTime,redirectEnd:info.redirectEndTime,fetchStart:info.postRedirectStartTime,
        domainLookupStart:conn?.domainLookupStartTime,domainLookupEnd:conn?.domainLookupEndTime,
        connectStart:conn?.connectionStartTime,connectEnd:conn?.connectionEndTime,
        secureConnectionStart:conn?.secureConnectionStartTime,requestStart:info.finalNetworkRequestStartTime,
        responseStart:info.finalNetworkResponseStartTime,responseEnd:info.endTime,transferSize,
        encodedBodySize:info.encodedBodySize,decodedBodySize:info.decodedBodySize,deliveryType,responseStatus
      }));
    }
  };
  for (const [key,value] of Object.entries(methods))
    Object.defineProperty(Performance.prototype,key,{value,configurable:true,writable:true});
  Object.defineProperty(Performance.prototype,"nodeTiming",{value:nodeTiming,configurable:true});
}
