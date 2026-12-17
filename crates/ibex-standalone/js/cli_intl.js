// @ref LLP 0019.003#31-paths — locale sorting for package and dependency names.
export function init(compare, lockdown, boundaries) {
  const {Intl} = globalThis;
  // An embedder may have locked the realm before installing the CLI host.
  if (!Object.isExtensible(Intl)) return;
  const slots = new WeakMap();
  function Collator(locales, options = {}) {
    if (!new.target) return new Collator(locales, options);
    // ICU4X can represent only two- or three-letter languages. Keep
    // looking through the validated list before using the realm default.
    const locale = Intl.getCanonicalLocales(locales).find(tag => tag.split("-")[0].length <= 3)
      || new Intl.NumberFormat().resolvedOptions().locale;
    const opt = (key, allowed, fallback) => {
      const value = options[key];
      if (value === undefined) return fallback;
      const str = String(value);
      if (!allowed.includes(str)) throw new RangeError("Invalid " + key);
      return str;
    };
    const usage = opt("usage", ["sort"], "sort");
    const sensitivity = opt("sensitivity", ["base","accent","case","variant"], "variant");
    const numeric = !!options.numeric;
    const caseFirst = opt("caseFirst", ["upper","lower","false"], "false");
    const ignorePunctuation = !!options.ignorePunctuation;
    const bound = (a,b) => compare(locale, sensitivity, numeric, caseFirst, ignorePunctuation, `${a}`, `${b}`);
    slots.set(this, {bound, options:{locale, usage, sensitivity, ignorePunctuation, collation:"default", numeric, caseFirst}});
  }
  Object.defineProperties(Collator.prototype, {
    compare:{get(){ return slots.get(this).bound; }, configurable:true},
    resolvedOptions:{value:function resolvedOptions(){ return {...slots.get(this).options}; }, writable:true, configurable:true},
    [Symbol.toStringTag]:{value:"Intl.Collator", configurable:true},
  });
  Object.defineProperty(Intl, "Collator", {value:Collator, writable:true, configurable:true});
  // @ref LLP 0019.003#31-paths — editors use both repeatable iteration
  // and random access by UTF-16 index into the unmodified input.
  const settings = new WeakMap();
  const sequences = new WeakMap();
  const requireSlot = (slots, receiver) => {
    const value = slots.get(receiver);
    if (!value) throw new TypeError("Invalid Intl.Segmenter receiver");
    return value;
  };
  function record({bounds, input, word}, i) {
    const index = bounds[i - 1] >>> 1;
    const segment = input.slice(index, bounds[i] >>> 1);
    const result = {segment, index, input};
    if (word) result.isWordLike = !!(bounds[i] & 1);
    return result;
  }
  function* iterate(state) {
    for (let i = 1; i < state.bounds.length; i++) yield record(state, i);
  }
  const segments = {};
  Object.defineProperties(segments, {
    [Symbol.iterator]: {value() {
      return iterate(requireSlot(sequences, this));
    }, writable:true, configurable:true},
    containing: {value(index) {
      const state = requireSlot(sequences, this);
      const pos = Math.trunc(+index) || 0;
      if (pos < 0 || pos >= state.input.length) return undefined;
      let lo = 1, hi = state.bounds.length - 1;
      while (lo < hi) {
        const mid = (lo + hi) >>> 1;
        if ((state.bounds[mid] >>> 1) > pos) hi = mid;
        else lo = mid + 1;
      }
      return record(state, lo);
    }, writable:true, configurable:true},
  });
  class Segmenter {
    constructor(locales = undefined, options = {}) {
      const locale = Intl.getCanonicalLocales(locales).find(tag => tag.split("-")[0].length <= 3)
        || new Intl.NumberFormat().resolvedOptions().locale;
      const matcher = options.localeMatcher;
      if (matcher !== undefined && !["lookup","best fit"].includes(String(matcher))) {
        throw new RangeError("Invalid localeMatcher");
      }
      const raw = options.granularity;
      const granularity = raw === undefined ? "grapheme" : String(raw);
      if (!["grapheme","word","sentence"].includes(granularity)) {
        throw new RangeError("Invalid granularity");
      }
      settings.set(this, {locale, granularity});
    }
    resolvedOptions() {
      return {...requireSlot(settings, this)};
    }
    segment(value) {
      const {granularity} = requireSlot(settings, this);
      const input = `${value}`;
      const bounds = new Uint32Array(boundaries(granularity, input).buffer);
      const result = Object.create(segments);
      sequences.set(result, {bounds, input, word:granularity === "word"});
      return result;
    }
  }
  Object.defineProperty(Segmenter.prototype, Symbol.toStringTag, {value:"Intl.Segmenter", configurable:true});
  Object.defineProperty(Intl, "Segmenter", {value:Segmenter, writable:true, configurable:true});
  if (lockdown) {
    Object.freeze(segments);
    Object.freeze(Segmenter.prototype);
    Object.freeze(Segmenter);
    Object.freeze(Collator.prototype);
    Object.freeze(Collator);
  }
}
