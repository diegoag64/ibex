#!/usr/bin/env node
/**
 * ibex3 Phase 0 multi-engine benchmark harness.
 *
 * Compares pinned Hermes (HBC), QuickJS-ng (if present), Bun (JSC), Node (V8),
 * and ibex3 on identical workloads, measuring:
 *   - Cold boot time (process launch + load bytecode + first checked answer)
 *   - Warm execution time (median of per-process means)
 *   - Peak RSS (VmHWM / maxrss in KiB)
 *   - Binary sizes (bytes)
 *
 * Usage:
 *   node bench/run.mjs [--cpu 2] [--samples 5] [--engines hermes,bun,node] [--out bench/baseline.json]
 *   cargo build --locked --release -p ibex-cli --features jit -p ibex-compiler-cli
 *   node bench/run.mjs --engines ibex3,ibex3-jit,bun,node [--warmup 20]
 *   node bench/run.mjs --apps --engines ibex3,node,bun [--samples 5]
 * Use a lightly populated TMPDIR. Bun scans parent directories during startup.
 *
 * @ref LLP 0001#reference-benchmarks-and-bars — Hermes <= 1.0x boot/exec/RSS bars
 */

import { spawnSync } from 'node:child_process';
import { existsSync, mkdtempSync, readFileSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { homedir, tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { allWorkloads } from './workloads.mjs';

function parseArgs(argv) {
  const opts = {
    cpu: null,
    samples: 5,
    warmup: null,
    engines: null,
    apps: false,
    filter: null,
    out: null,
  };
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (a === '--cpu') opts.cpu = argv[++i];
    else if (a === '--apps') opts.apps = true;
    else if (a === '--samples') opts.samples = Number(argv[++i]);
    else if (a === '--warmup') opts.warmup = Number(argv[++i]);
    else if (a === '--engines') opts.engines = (argv[++i] ?? '').split(',').filter(Boolean);
    else if (a === '--filter') opts.filter = argv[++i];
    else if (a === '--out') opts.out = argv[++i];
    else throw new Error(`Unknown option: ${a}`);
  }
  return opts;
}

function which(cmd) {
  const r = spawnSync('which', [cmd], { encoding: 'utf8' });
  return r.status === 0 ? r.stdout.trim() : null;
}

function detectEngines(includeJit) {
  const home = homedir();
  const hermesBin = process.env.HERMES_BIN || join(home, '.cache/exact/hermes-linux/install/bin/hermes');
  const hermescBin = process.env.HERMESC_BIN || join(home, '.cache/exact/hermes-linux/install/bin/hermesc');
  const shermesBin = process.env.SHERMES_BIN
    || (existsSync(join(home, '.cache/ibex3-bench/shermes-build/bin/shermes'))
      ? join(home, '.cache/ibex3-bench/shermes-build/bin/shermes')
      : join(home, '.cache/exact/hermes-linux/build/bin/shermes'));
  const qjsBin = process.env.QJS_BIN || which('qjs');
  const bunBin = process.env.BUN_BIN || which('bun');
  const nodeBin = process.env.NODE_BIN || which('node');
  const ibexBin = process.env.IBEX3_BIN || resolve('target/release/ibex3');
  const ibexCompiler = process.env.IBEX3C_BIN || resolve('target/release/ibex3c');
  const ibexAotRt = process.env.IBEX_AOT_RT_LIB || resolve('target/release/libibex_aot_rt.a');

  const engines = {};
  if (existsSync(hermesBin) && existsSync(hermescBin)) {
    engines.hermes = { bin: hermesBin, compiler: hermescBin };
  }
  if (existsSync(shermesBin)) {
    engines['static-hermes'] = { bin: shermesBin, compiler: shermesBin };
  }
  if (qjsBin && existsSync(qjsBin)) {
    engines.quickjs = { bin: qjsBin };
  }
  if (bunBin && existsSync(bunBin)) {
    engines.bun = { bin: bunBin };
    engines['bun-aot'] = { bin: bunBin, compiler: bunBin };
  }
  if (nodeBin && existsSync(nodeBin)) {
    engines.node = { bin: nodeBin };
  }
  if (existsSync(ibexBin) && existsSync(ibexCompiler)) {
    engines.ibex3 = { bin: ibexBin, compiler: ibexCompiler };
    // The feature is optional. Only attempt --jit when explicitly requested.
    if (includeJit) engines['ibex3-jit'] = engines.ibex3;
  }
  if (existsSync(ibexCompiler) && existsSync(ibexAotRt)) {
    engines['ibex3-aot'] = { bin: ibexBin, compiler: ibexCompiler };
  }
  return engines;
}

function wrapBoot(src, engine) {
  const emit = engine === 'hermes' || engine === 'static-hermes' || engine === 'quickjs' || engine === 'ibex3' || engine === 'ibex3-aot'
    ? 'print("OK " + benchMain());'
    : 'console.log("OK " + benchMain());';
  return `${src}\n${emit}\n`;
}

function wrapWarm(src, engine, warmup, runs) {
  const now = engine === 'hermes' || engine === 'static-hermes' || engine === 'quickjs'
    ? 'Date.now()'
    : (engine === 'ibex3' || engine === 'ibex3-aot')
      ? '(typeof __ibex_now_ms === "function" ? __ibex_now_ms() : Date.now())'
      : '(typeof performance !== "undefined" ? performance.now() : Date.now())';
  const emit = engine === 'hermes' || engine === 'static-hermes' || engine === 'quickjs' || engine === 'ibex3' || engine === 'ibex3-aot'
    ? 'print'
    : 'console.log';
  return `${src}
let _ans = benchMain();
for (let _w = 1; _w < ${warmup}; _w++) {
  if (benchMain() !== _ans) throw new Error("Inconsistent warmup answer");
}
const _t0 = ${now};
for (let _r = 0; _r < ${runs}; _r++) {
  if (benchMain() !== _ans) throw new Error("Inconsistent timed answer");
}
const _t1 = ${now};
${emit}("OK " + _ans + " " + ((_t1 - _t0) / ${runs}));
`;
}

function prepare(workDir, id, body, eng, engine) {
  const js = join(workDir, `${id}.${eng}.js`);
  writeFileSync(js, body);
  if (!engine.compiler) return { cmd: engine.bin, args: [js], bytes: statSync(js).size };

  const compile = (output, args) => {
    const c = spawnSync(engine.compiler, args, { encoding: 'utf8' });
    if (c.status !== 0) {
      const reason = c.error?.message || c.signal || c.stderr || c.stdout || `exit ${c.status}`;
      throw new Error(`${engine.compiler} failed: ${reason}`);
    }
    return statSync(output).size;
  };

  if (eng === 'ibex3') {
    const ibc = join(workDir, `${id}.ibc`);
    return { cmd: engine.bin, args: [ibc], bytes: compile(ibc, [js, '-o', ibc]) };
  }
  if (eng === 'hermes') {
    const hbc = join(workDir, `${id}.hbc`);
    return { cmd: engine.bin, args: [hbc], bytes: compile(hbc, ['-O', '-emit-binary', '-out', hbc, js]) };
  }

  const bin = join(workDir, `${id}.${eng}`);
  let args;
  if (eng === 'ibex3-aot') args = ['--aot', js, '-o', bin];
  else if (eng === 'static-hermes') args = ['-O', '-o', bin, js];
  else if (eng === 'bun-aot') args = ['build', '--compile', js, '--outfile', bin];
  else throw new Error(`Unknown compiler for ${eng}`);
  return { cmd: bin, args: [], bytes: compile(bin, args) };
}

function runTimed(cmd, args, cpu) {
  const isDarwin = process.platform === 'darwin';
  // /usr/bin/time has ~1.5 MiB RSS so fork() doesn't impose a high maxrss floor.
  const baseArgs = (!isDarwin && cpu !== null) ? ['taskset', '-c', String(cpu), cmd, ...args] : [cmd, ...args];
  const timeArgs = isDarwin ? ['-l', ...baseArgs] : ['-f', '__IBEX_RSS__ %M', ...baseArgs];
  const t0 = process.hrtime.bigint();
  const r = spawnSync('/usr/bin/time', timeArgs, {
    encoding: 'utf8',
    maxBuffer: 16 * 1024 * 1024,
  });
  const t1 = process.hrtime.bigint();
  let rssKib = 0;
  const errLines = [];
  for (const line of (r.stderr || '').split('\n')) {
    if (isDarwin) {
      const m = /^\s*(\d+)\s+maximum resident set size/.exec(line);
      if (m) rssKib = Math.round(Number(m[1]) / 1024);
      else if (line && !/^\s*[\d.]+\s+(real|user|sys)\b/.test(line) && !/^\s*\d+\s+(average|peak|page|swap|block|messages|signals|voluntary|involuntary|instructions|cycles)/.test(line)) {
        errLines.push(line);
      }
    } else {
      const m = /^__IBEX_RSS__\s+(\d+)/.exec(line);
      if (m) rssKib = Number(m[1]);
      else if (line) errLines.push(line);
    }
  }
  return {
    code: r.status ?? 1,
    stdout: r.stdout || '',
    stderr: r.error?.message ?? r.signal ?? errLines.join('\n'),
    wall_ms: Number(t1 - t0) / 1e6,
    rss_kib: rssKib,
  };
}

function median(vals) {
  const s = [...vals].sort((a, b) => a - b);
  const mid = Math.floor(s.length / 2);
  return s.length % 2 ? s[mid] : (s[mid - 1] + s[mid]) / 2;
}

function main() {
  const opts = parseArgs(process.argv.slice(2));
  const detected = detectEngines(opts.engines?.includes('ibex3-jit'));
  const errors = [];
  if (!Number.isSafeInteger(opts.samples) || opts.samples < 1) {
    errors.push('--samples must be a positive integer.');
  }
  if (opts.warmup !== null && (!Number.isSafeInteger(opts.warmup) || opts.warmup < 1)) {
    errors.push('--warmup must be a positive integer.');
  }
  let names = [];
  if (opts.engines !== null) {
    if (opts.engines.length === 0) {
      errors.push('--engines requires at least one engine name.');
    } else {
      const missing = opts.engines.filter((e) => !Object.hasOwn(detected, e));
      if (missing.length > 0) {
        const available = Object.keys(detected).join(', ') || 'none';
        errors.push(`Requested engine(s) not available: ${missing.join(', ')} (available: ${available})`);
      }
      names = [...new Set(opts.engines)];
    }
  } else {
    names = Object.keys(detected);
    if (names.length === 0) {
      errors.push('No engines found.');
    }
  }

  const suite = opts.apps ? [
    ['exact3-shop-page', '1834000098'],
    ['server-access-log', '306537848'],
    ['server-position-feed', '-994722320'],
  ].map(([id, expected]) => ({
    id, expected, kind: 'exec', innerRuns: 8,
    src: readFileSync(new URL(`./apps/${id}.js`, import.meta.url), 'utf8'),
  })) : allWorkloads();
  const workloads = suite.filter((w) => !opts.filter || w.id.includes(opts.filter));
  if (workloads.length === 0) {
    errors.push(
      opts.filter
        ? `No workloads matched filter "${opts.filter}".`
        : 'No workloads selected.',
    );
  }

  if (errors.length > 0) {
    for (const err of errors) console.error(err);
    process.exit(1);
  }

  const workDir = mkdtempSync(join(tmpdir(), 'ibex3-bench-'));
  try {
    benchmark(opts, detected, names, workloads, workDir);
  } finally {
    rmSync(workDir, { recursive: true, force: true });
  }
}

function benchmark(opts, detected, names, workloads, workDir) {
  const results = {
    meta: {
      date: new Date().toISOString(),
      cpu: opts.cpu,
      tmpdir: tmpdir(),
      samples: opts.samples,
      engines: Object.fromEntries(names.map((n) => [n, {
        bin: detected[n].bin,
        bin_bytes: statSync(detected[n].bin).size,
      }])),
    },
    workloads: {},
  };

  console.log(`ibex3 benchmark harness — engines: ${names.join(', ')} (samples=${opts.samples}, cpu=${opts.cpu ?? 'any'})\n`);
  for (const n of names) {
    const mb = (results.meta.engines[n].bin_bytes / (1024 * 1024)).toFixed(2);
    console.log(`  binary ${n.padEnd(8)} ${mb} MiB (${detected[n].bin})`);
  }
  console.log('');

  let failures = 0;
  for (const w of workloads) {
    const isBoot = w.kind === 'boot';
    const warmup = isBoot ? 0 : (opts.warmup ?? (w.id === 'j3-json-1m' || w.id === 'j7-u8-16m' ? 1 : 2));
    const innerRuns = isBoot ? 1 : (w.innerRuns ?? (w.id.startsWith('j1-') ? 5 : 3));
    const row = { kind: w.kind, expected: w.expected, warmup, innerRuns, engines: {} };
    results.workloads[w.id] = row;

    // Compile once so the interpreter and JIT run the very same bytecode.
    const artifacts = new Map();
    const runs = [];
    for (const name of names) {
      const eng = name === 'ibex3-jit' ? 'ibex3' : name;
      if (!artifacts.has(eng)) {
        try {
          const body = isBoot ? wrapBoot(w.src, eng) : wrapWarm(w.src, eng, warmup, innerRuns);
          artifacts.set(eng, prepare(workDir, w.id, body, eng, detected[eng]));
        } catch (e) {
          artifacts.set(eng, { error: e.message });
        }
      }
      const { cmd, args, bytes, error } = artifacts.get(eng);
      runs.push({
        name, cmd, bytes, error,
        args: name === 'ibex3-jit' && !error ? ['--jit', ...args] : args,
        wall: [], exec: [], rss: [],
      });
    }

    // @ref LLP 0032#83-osr-and-ssa-follow-up-2026-12-11 — rotate engines between fresh processes
    for (let s = 0; s < opts.samples; s++) {
      for (let i = 0; i < runs.length; i++) {
        const run = runs[(s + i) % runs.length];
        if (run.error) continue;
        const r = runTimed(run.cmd, run.args, opts.cpu);
        const line = r.stdout.trim().split('\n').at(-1);
        const fields = line.split(/\s+/);
        const elapsed = Number(fields[2]);
        if (r.code !== 0) {
          run.error = `exit ${r.code}: ${r.stderr} ${r.stdout}`.trim();
        } else if (fields[0] !== 'OK' || fields[1] !== w.expected) {
          run.error = `wrong answer "${line}", expected "OK ${w.expected}"`;
        } else if (fields.length !== (isBoot ? 2 : 3) || (!isBoot && (!Number.isFinite(elapsed) || elapsed < 0))) {
          run.error = `invalid timing output "${line}"`;
        }
        if (run.error) {
          run.error = `sample ${s + 1}: ${run.error}`;
          continue;
        }
        run.wall.push(r.wall_ms);
        run.rss.push(r.rss_kib);
        if (!isBoot) run.exec.push(elapsed);
      }
    }

    const rowParts = [w.id.padEnd(16)];
    for (const { name, bytes, error, wall, exec, rss } of runs) {
      if (error) {
        failures++;
        console.error(`${name} failed on ${w.id}: ${error}`);
        row.engines[name] = { error };
        rowParts.push(`${name}=FAILED`.padEnd(28));
        continue;
      }
      const metricMs = median(isBoot ? wall : exec);
      const rssKib = median(rss);
      row.engines[name] = {
        ms: Number(metricMs.toFixed(3)),
        wall_ms: Number(median(wall).toFixed(3)),
        rss_kib: rssKib,
        artifact_bytes: bytes,
      };
      rowParts.push(`${name}=${metricMs.toFixed(2)}ms (${(rssKib / 1024).toFixed(1)}M)`.padEnd(28));
    }
    console.log('  ' + rowParts.join(' '));
  }

  if (failures) process.exitCode = 1;
  if (opts.out) {
    writeFileSync(opts.out, JSON.stringify(results, null, 2) + '\n');
    console.log(`\nWrote ${opts.out}`);
  }
}

main();
