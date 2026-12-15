// Run the upstream V8 Benchmark Suite v7 driver in a fresh interpreter process.
// Usage: node bench/v8-v7.mjs [--samples 3] [--source-dir /path/to/v8/benchmarks]
// IBEX3_BIN and IBEX3C_BIN select the VM and bytecode compiler.
import { execFileSync } from 'node:child_process';
import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { parseArgs } from 'node:util';

const { values } = parseArgs({ options: {
  samples: { type: 'string', default: '3' },
  'source-dir': { type: 'string' },
} });
const samples = Number(values.samples);
if (!Number.isSafeInteger(samples) || samples < 1) throw new Error('--samples must be a positive integer');

const revision = 'cd697a038d173b960e8a1b3c8867fb2b19cd80bf'; // V8 3.29.81
const local = values['source-dir'];
async function source(name) {
  if (local) return readFile(join(local, name), 'utf8');
  const url = `https://raw.githubusercontent.com/v8/v8/${revision}/benchmarks/${name}`;
  const res = await fetch(url);
  if (!res.ok) throw new Error(`HTTP ${res.status} for ${url}`);
  return res.text();
}

// Preserve run.js load order and classic-script globals in a single Ibex module.
const driver = await source('run.js');
const load = /^load\('([\w-]+\.js)'\);$/gm;
const inputs = await Promise.all(Array.from(driver.matchAll(load), m => source(m[1])));
if (inputs.length !== 9) throw new Error('Expected base.js and eight V8-v7 workloads');
const suite = [...inputs, driver.replace(load, '')].join('\n');

const vm = process.env.IBEX3_BIN || resolve(import.meta.dirname, '../target/release/ibex3');
const compiler = process.env.IBEX3C_BIN || resolve(import.meta.dirname, '../target/release/ibex3c');
const work = await mkdtemp(join(tmpdir(), 'ibex-v8-v7-'));
const js = join(work, 'suite.js');
const ibc = join(work, 'suite.ibc');
try {
  await writeFile(js, suite);
  execFileSync(compiler, ['--script', js, '-o', ibc], { stdio: 'inherit' });
  const scores = [];
  for (let i = 0; i < samples; i++) {
    // The upstream driver replaces Math.random and modifies built-in prototypes.
    const result = execFileSync(vm, ['--no-lockdown', '--max-heap-mb', '512', ibc], { encoding: 'utf8' });
    process.stdout.write(result);
    const match = /^Score \(version 7\): (\d+(?:\.\d+)?)$/m.exec(result);
    if (!match || Number(match[1]) <= 0) throw new Error('V8-v7 did not finish all eight workloads');
    scores.push(Number(match[1]));
  }
  scores.sort((a, b) => a - b);
  const mid = Math.floor(scores.length / 2);
  const median = scores.length % 2 ? scores[mid] : (scores[mid - 1] + scores[mid]) / 2;
  console.log(`Median V8-v7 score (${samples} runs): ${median}`);
} finally {
  await rm(work, { recursive: true, force: true });
}
