#!/usr/bin/env node
/**
 * Reproducible attribution benchmark suite for LLP 0029 (`ibex-ssa` dual-driver AOT / JIT).
 *
 * Measures:
 *   1. `micro-s2a`: isolated S2a hot-loop primitives (`charCodeAt`, `mixHash`, `slice+Set.has`,
 *      `alloc_obj2_push`, `appendDelta`, `try_json_parse`) on `ibex3` interp, optional `full AOT`,
 *      and `bun`.
 *   2. `j4-schema`: schema-validator closure-inlining + allocation-sinking canonical workload.
 *   3. `s2a-split`: real `bench/coding-harness/core/` `AnthropicStreamAssembler` +
 *      `StreamingMarkdownRenderer` + `highlightCodeLine` split across JSON.parse vs JS stages.
 *   4. `real-apps`: optional JS-vs-Native CPU-profile attribution + wall-time summary across the
 *      10 cached real-world apps (`~/.cache/ibex3-real-apps/work/*.{bundle.mjs,ibc}`).
 *
 * Usage:
 *   node bench/attribution.mjs [--samples 5] [--bun] [--aot] [--real-apps] [--json out.json]
 */

import { execFileSync, spawnSync } from 'node:child_process';
import { existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { homedir, tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const IBEX3 = process.env.IBEX3_BIN || join(ROOT, 'target/release/ibex3');
const IBEX3C = process.env.IBEX3C_BIN || join(ROOT, 'target/release/ibex3c');
const BUN_BIN = process.env.BUN_BIN
  || (existsSync(join(homedir(), '.bun-1.4.5/bin/bun'))
    ? join(homedir(), '.bun-1.4.5/bin/bun')
    : 'bun');
const REAL_APPS_WORK = join(homedir(), '.cache', 'ibex3-real-apps', 'work');
const WORK = join(tmpdir(), 'ibex3-llp0029-attribution');

const args = process.argv.slice(2);
let samples = 5;
let runBun = false;
let runAot = false;
let runRealApps = false;
let jsonOut = null;

for (let i = 0; i < args.length; i++) {
  const a = args[i];
  if (a === '--samples') samples = Math.max(1, Number(args[++i] || 5));
  else if (a === '--bun') runBun = true;
  else if (a === '--aot') runAot = true;
  else if (a === '--real-apps') runRealApps = true;
  else if (a === '--json') jsonOut = args[++i];
}

if (!existsSync(IBEX3) || !existsSync(IBEX3C)) {
  console.error('Missing release binaries. Run: cargo build --release -p ibex-cli --features inspect -p ibex-compiler-cli -p ibex-aot-rt');
  process.exit(1);
}

mkdirSync(WORK, { recursive: true });

function median(arr) {
  const s = [...arr].sort((a, b) => a - b);
  const m = Math.floor(s.length / 2);
  return s.length % 2 ? s[m] : (s[m - 1] + s[m]) / 2;
}

function runTimedMs(cmd, cmdArgs) {
  const t0 = performance.now();
  const out = execFileSync(cmd, cmdArgs, { encoding: 'utf8', maxBuffer: 64 * 1024 * 1024 });
  return { ms: performance.now() - t0, stdout: out.trim() };
}

function compileIbc(srcPath, ibcPath) {
  execFileSync(IBEX3C, [srcPath, '-o', ibcPath], { stdio: 'inherit' });
}

function compileFullAot(srcPath, aotPath) {
  const t0 = performance.now();
  execFileSync(IBEX3C, [srcPath, '--aot', '-o', aotPath], { stdio: 'inherit' });
  return performance.now() - t0;
}

const MICRO_S2A_SRC = `"use strict";
const sampleCode = [
  "\`\`\`ts\\n",
  "export function highlightToken(src: string, idx: number): number {\\n",
  "  // scan identifier or numeric literal\\n",
  "  let h = 2166136261 | 0;\\n",
  "  for (let i = idx; i < src.length; i++) {\\n",
  "    const c = src.charCodeAt(i);\\n",
  "    if (c === 34 || c === 39) return h;\\n",
  "    h = Math.imul(h ^ c, 16777619) | 0;\\n",
  "  }\\n",
  "  return h;\\n",
  "}\\n",
  "\`\`\`\\n",
  "Summary: checked **12 files** and \`validateSchema\` passed cleanly.\\n",
];
const TS_KEYWORDS = new Set([
  "import", "export", "from", "const", "let", "var", "function", "return", "if", "else",
  "for", "while", "switch", "case", "break", "continue", "async", "await", "try", "catch",
  "finally", "throw", "new", "class", "interface", "type", "extends", "implements", "typeof",
  "true", "false", "null", "undefined", "void", "number", "string", "boolean", "fn", "pub",
  "struct", "enum", "match", "impl", "use", "mut",
]);
function bench(name, fn) {
  const t0 = Date.now();
  const r = fn();
  return [name, Date.now() - t0, r];
}
const r1 = bench("charCodeAt_800k", () => {
  let s = 0;
  for (let k = 0; k < 20000; k++) {
    const line = sampleCode[k % sampleCode.length];
    for (let i = 0; i < line.length; i++) s += line.charCodeAt(i);
  }
  return s;
});
const r2 = bench("mixHash_25k", () => {
  let h = 2166136261 | 0;
  for (let k = 0; k < 25000; k++) {
    const s = sampleCode[k % sampleCode.length];
    const step = s.length > 64 ? 4 : 1;
    for (let i = 0; i < s.length; i += step) h = Math.imul(h ^ s.charCodeAt(i), 16777619) | 0;
  }
  return h;
});
const r3 = bench("slice_set_has_200k", () => {
  let hits = 0;
  const line = sampleCode[1];
  for (let k = 0; k < 200000; k++) {
    const w = line.slice(0, 6);
    if (TS_KEYWORDS.has(w)) hits++;
  }
  return hits;
});
const r4 = bench("alloc_obj2_push_200k", () => {
  let tot = 0;
  const line = sampleCode[1];
  for (let k = 0; k < 20000; k++) {
    const spans = [];
    for (let j = 0; j < 10; j++) spans.push({ text: line, style: j });
    tot += spans.length;
  }
  return tot;
});
const r5 = bench("appendDelta_str_20k", () => {
  let partial = "";
  let lines = 0;
  for (let k = 0; k < 20000; k++) {
    partial += sampleCode[k % sampleCode.length];
    let nl = partial.indexOf("\\n");
    while (nl !== -1) {
      const raw = partial.slice(0, nl);
      partial = partial.slice(nl + 1);
      lines += raw.length;
      nl = partial.indexOf("\\n");
    }
  }
  return lines;
});
const p = JSON.stringify({ type: "content_block_delta", delta: { type: "text_delta", text: sampleCode[1] } });
const r6 = bench("try_json_parse_25k", () => {
  let c = 0;
  for (let k = 0; k < 25000; k++) {
    try {
      const ev = JSON.parse(p);
      if (ev.type === "content_block_delta") c += ev.delta.text.length;
    } catch {}
  }
  return c;
});
console.log(JSON.stringify([r1, r2, r3, r4, r5, r6]));
`;

const J4_SCHEMA_SRC = `"use strict";
function vStr(min, max) {
  return (v, path) => {
    if (typeof v !== "string" || v.length < min || v.length > max) return { ok: false, path };
    return { ok: true, value: v };
  };
}
function vNum(min, max) {
  return (v, path) => {
    if (typeof v !== "number" || v < min || v > max) return { ok: false, path };
    return { ok: true, value: v };
  };
}
function vBool() {
  return (v, path) => {
    if (typeof v !== "boolean") return { ok: false, path };
    return { ok: true, value: v };
  };
}
function vObj(shape) {
  const keys = Object.keys(shape);
  return (v, path) => {
    if (typeof v !== "object" || v === null) return { ok: false, path };
    const out = {};
    for (let i = 0; i < keys.length; i++) {
      const k = keys[i];
      const r = shape[k](v[k], path + "." + k);
      if (!r.ok) return r;
      out[k] = r.value;
    }
    return { ok: true, value: out };
  };
}
const Schema = vObj({
  id: vNum(0, 1000000),
  name: vStr(3, 64),
  active: vBool(),
  meta: vObj({ platform: vNum(1, 16), minute: vNum(0, 59), code: vStr(2, 16) }),
});
const RECORDS = new Array(10000);
for (let i = 0; i < 10000; i++) {
  RECORDS[i] = {
    id: i,
    name: "train_" + i,
    active: (i & 1) === 0,
    meta: { platform: (i & 7) + 1, minute: i % 60, code: "CT" + (i & 15) },
  };
}
const t0 = Date.now();
let okCount = 0;
let idSum = 0;
for (let i = 0; i < RECORDS.length; i++) {
  const r = Schema(RECORDS[i], "root");
  if (r.ok) {
    okCount++;
    idSum += r.value.id + r.value.meta.platform;
  }
}
console.log(JSON.stringify({ ms: Date.now() - t0, checksum: okCount * 100000000 + idSum }));
`;

const S2A_SPLIT_SRC = `
import { AnthropicStreamAssembler } from ${JSON.stringify(join(ROOT, 'bench/coding-harness/core/anthropic_stream.ts'))};
import { StreamingMarkdownRenderer, highlightCodeLine } from ${JSON.stringify(join(ROOT, 'bench/coding-harness/core/markdown_tui.ts'))};

const payloads = [];
const sampleCode = [
  "\`\`\`ts\\n",
  "export function highlightToken(src: string, idx: number): number {\\n",
  "  // scan identifier or numeric literal\\n",
  "  let h = 2166136261 | 0;\\n",
  "  for (let i = idx; i < src.length; i++) {\\n",
  "    const c = src.charCodeAt(i);\\n",
  "    if (c === 34 || c === 39) return h;\\n",
  "    h = Math.imul(h ^ c, 16777619) | 0;\\n",
  "  }\\n",
  "  return h;\\n",
  "}\\n",
  "\`\`\`\\n",
  "Summary: checked **12 files** and \`validateSchema\` passed cleanly.\\n",
];
for (let i = 0; i < 25000; i++) {
  const m = i % 25;
  if (m === 0) {
    payloads.push(JSON.stringify({ type: "content_block_start", content_block: { type: "tool_use", id: "toolu_" + i, name: "Read" } }));
  } else if (m === 1) {
    payloads.push(JSON.stringify({ type: "content_block_delta", delta: { type: "input_json_delta", partial_json: '{"file_path":"/src/app_' + i + '.ts",' } }));
  } else if (m === 2) {
    payloads.push(JSON.stringify({ type: "content_block_delta", delta: { type: "input_json_delta", partial_json: '"offset":1,"limit":200}' } }));
  } else if (m === 3) {
    payloads.push(JSON.stringify({ type: "content_block_stop" }));
  } else if (m % 5 === 0) {
    payloads.push(JSON.stringify({ type: "content_block_delta", delta: { type: "thinking_delta", thinking: "Inspecting module graph edge #" + i + " for cycle safety." } }));
  } else {
    payloads.push(JSON.stringify({ type: "content_block_delta", delta: { type: "text_delta", text: sampleCode[i % sampleCode.length] } }));
  }
}
let t0 = Date.now();
let cnt = 0;
for (let i = 0; i < payloads.length; i++) { const o = JSON.parse(payloads[i]); if (o.type) cnt++; }
const jsonParseMs = Date.now() - t0;

t0 = Date.now();
const asm = new AnthropicStreamAssembler();
const texts = [];
for (let i = 0; i < payloads.length; i++) {
  const txt = asm.feedDataPayload(payloads[i]);
  if (txt) texts.push(txt);
}
const asmMs = Date.now() - t0;

t0 = Date.now();
const md = new StreamingMarkdownRenderer();
for (let i = 0; i < texts.length; i++) md.appendDelta(texts[i]);
md.flush();
const mdMs = Date.now() - t0;

t0 = Date.now();
let spans = 0;
for (let i = 0; i < 20000; i++) spans += highlightCodeLine(sampleCode[i % sampleCode.length], "ts").length;
const hlMs = Date.now() - t0;

console.log(JSON.stringify({ jsonParseMs, asmMs, mdMs, hlMs, totalAsmPlusMd: asmMs + mdMs, cnt, lines: md.lines.length, spans }));
`;

const microJs = join(WORK, 'micro_s2a.js');
const microIbc = join(WORK, 'micro_s2a.ibc');
const j4Js = join(WORK, 'j4_schema.js');
const j4Ibc = join(WORK, 'j4_schema.ibc');
const s2aTs = join(WORK, 's2a_split.ts');
const s2aBundle = join(WORK, 's2a_split.bundle.mjs');
const s2aIbc = join(WORK, 's2a_split.ibc');

writeFileSync(microJs, MICRO_S2A_SRC);
writeFileSync(j4Js, J4_SCHEMA_SRC);
writeFileSync(s2aTs, S2A_SPLIT_SRC);

compileIbc(microJs, microIbc);
compileIbc(j4Js, j4Ibc);

const hasS2a = existsSync(join(ROOT, 'bench/coding-harness/core/anthropic_stream.ts'));
if (hasS2a) {
  const b = spawnSync(BUN_BIN, ['build', s2aTs, '--outfile', s2aBundle, '--target=browser'], { stdio: 'inherit' });
  if (b.status === 0) compileIbc(s2aBundle, s2aIbc);
}

const results = { host: `${process.platform}/${process.arch}`, samples, microS2a: {}, j4Schema: {}, s2aSplit: {}, realApps: {} };

function measureMicro(label, cmd, cmdArgs) {
  const byKey = new Map();
  let checksums = null;
  for (let i = 0; i < samples; i++) {
    const { stdout } = runTimedMs(cmd, cmdArgs);
    const rows = JSON.parse(stdout.split('\n').pop());
    if (!checksums) checksums = Object.fromEntries(rows.map(([k, , v]) => [k, v]));
    for (const [k, ms, v] of rows) {
      if (v !== checksums[k]) throw new Error(`checksum mismatch in ${label}/${k}: ${v} != ${checksums[k]}`);
      if (!byKey.has(k)) byKey.set(k, []);
      byKey.get(k).push(ms);
    }
  }
  const med = {};
  for (const [k, vals] of byKey.entries()) med[k] = median(vals);
  results.microS2a[label] = med;
  return checksums;
}

const microChecks = measureMicro('ibex3_interp', IBEX3, [microIbc]);
if (runAot) {
  const aotBin = join(WORK, 'micro_s2a.aot');
  results.microS2a.aotCompileMs = Math.round(compileFullAot(microJs, aotBin));
  measureMicro('ibex3_full_aot', aotBin, []);
}
if (runBun) {
  const bunChecks = measureMicro('bun', BUN_BIN, [microJs]);
  for (const k of Object.keys(microChecks)) {
    if (bunChecks[k] !== microChecks[k]) throw new Error(`Bun parity mismatch on ${k}`);
  }
}

function measureJ4(label, cmd, cmdArgs) {
  const wall = [];
  const inner = [];
  let chk = null;
  for (let i = 0; i < samples; i++) {
    const r = runTimedMs(cmd, cmdArgs);
    const parsed = JSON.parse(r.stdout.split('\n').pop());
    if (chk === null) chk = parsed.checksum;
    else if (parsed.checksum !== chk) throw new Error(`j4 checksum drift in ${label}`);
    wall.push(Number(r.ms.toFixed(2)));
    inner.push(parsed.ms);
  }
  results.j4Schema[label] = { innerMs: median(inner), wallMs: Number(median(wall).toFixed(2)), checksum: chk };
}

measureJ4('ibex3_interp', IBEX3, [j4Ibc]);
if (runAot) {
  const aotBin = join(WORK, 'j4_schema.aot');
  results.j4Schema.aotCompileMs = Math.round(compileFullAot(j4Js, aotBin));
  measureJ4('ibex3_full_aot', aotBin, []);
}
if (runBun) measureJ4('bun', BUN_BIN, [j4Js]);

if (existsSync(s2aIbc)) {
  function measureS2a(label, cmd, cmdArgs) {
    const keys = ['jsonParseMs', 'asmMs', 'mdMs', 'hlMs', 'totalAsmPlusMd'];
    const buckets = Object.fromEntries(keys.map((k) => [k, []]));
    for (let i = 0; i < samples; i++) {
      const { stdout } = runTimedMs(cmd, cmdArgs);
      const parsed = JSON.parse(stdout.split('\n').pop());
      for (const k of keys) buckets[k].push(parsed[k]);
    }
    results.s2aSplit[label] = Object.fromEntries(keys.map((k) => [k, median(buckets[k])]));
  }
  measureS2a('ibex3_interp', IBEX3, [s2aIbc]);
  if (runAot) {
    const aotBin = join(WORK, 's2a_split.aot');
    results.s2aSplit.aotCompileMs = Math.round(compileFullAot(s2aBundle, aotBin));
    measureS2a('ibex3_full_aot', aotBin, []);
  }
  if (runBun) measureS2a('bun', BUN_BIN, [s2aBundle]);
}

if (runRealApps && existsSync(REAL_APPS_WORK)) {
  const apps = [
    'react-tsx-native', 'react-dom-ssr', 'edge-api-hono', 'graphql-engine',
    'search-etl-minisearch', 'css-linter-postcss', 'prettier-format-js',
    'protocols-msgpack-xml-csv', 'spatial-delaunay-rbush', 'async-sse-pipeline',
  ];
  for (const app of apps) {
    const ibc = join(REAL_APPS_WORK, `${app}.ibc`);
    const bundle = join(REAL_APPS_WORK, `${app}.bundle.mjs`);
    if (!existsSync(ibc)) continue;
    const ibexMs = [];
    let check = '';
    for (let i = 0; i < samples; i++) {
      const { stdout } = runTimedMs(IBEX3, [ibc]);
      const parsed = JSON.parse(stdout.split('\n').pop());
      ibexMs.push(parsed.ms);
      check = parsed.check;
    }
    const entry = { ibex3Ms: median(ibexMs), check };
    const profPath = join(WORK, `${app}.cpuprofile`);
    const profRun = spawnSync(IBEX3, ['--cpu-profile', profPath, ibc], { encoding: 'utf8' });
    if (profRun.status === 0 && existsSync(profPath)) {
      // Forward-interval V8 `.cpuprofile` convention (`ibex-inspect/src/profiler.rs`):
      // duration(samples[i]) = timeDeltas[i + 1] (and final interval ends at endTime).
      const prof = JSON.parse(readFileSync(profPath, 'utf8'));
      const byId = new Map((prof.nodes || []).map((n) => [n.id, n]));
      let jsUs = 0;
      let natUs = 0;
      const samps = prof.samples || [];
      const deltas = prof.timeDeltas || [];
      let sumD = 0;
      for (const d of deltas) sumD += d || 0;
      const tailUs = Math.max(0, ((prof.endTime || 0) - (prof.startTime || 0)) - sumD);
      for (let si = 0; si < samps.length; si++) {
        const n = byId.get(samps[si]);
        const dt = (si + 1 < deltas.length) ? (deltas[si + 1] || 0) : tailUs;
        if ((n?.callFrame?.url || '') === '[native]') natUs += dt;
        else jsUs += dt;
      }
      const totUs = jsUs + natUs;
      if (totUs > 0) {
        entry.jsPct = Number(((100 * jsUs) / totUs).toFixed(1));
        entry.nativePct = Number(((100 * natUs) / totUs).toFixed(1));
      }
    }
    if (runBun && existsSync(bundle)) {
      const bunMs = [];
      for (let i = 0; i < samples; i++) {
        const { stdout } = runTimedMs(BUN_BIN, [bundle]);
        const parsed = JSON.parse(stdout.split('\n').pop());
        if (parsed.check !== check) throw new Error(`real-app parity mismatch on ${app}`);
        bunMs.push(parsed.ms);
      }
      entry.bunMs = median(bunMs);
    }
    results.realApps[app] = entry;
  }
}

console.log(JSON.stringify(results, null, 2));
if (jsonOut) writeFileSync(jsonOut, JSON.stringify(results, null, 2) + '\n');
