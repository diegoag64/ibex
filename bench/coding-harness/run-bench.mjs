#!/usr/bin/env node
// @ref LLP 0025#4-deterministic-offline-replay-suite-s1s4
// Deterministic 5-arm headless coding-harness benchmark runner (`ibex3` Hybrid vs Bun AOT).

import fs from "node:fs";
import http from "node:http";
import os from "node:os";
import path from "node:path";
import zlib from "node:zlib";
import { execFileSync, spawn, spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(__dirname, "../..");
const DEFAULT_ARMS = [
  "bun-aot-idiomatic",
  "bun-aot-emitted",
  "ibex-interp",
  "ibex-leaves",
  "ibex-hybrid-128",
];
const DEFAULT_SCENARIOS = ["s1", "s2a", "s2b", "s3", "s4"];

function parseFlags(argv) {
  const cfg = {
    arms: DEFAULT_ARMS.slice(),
    scenarios: DEFAULT_SCENARIOS.slice(),
    save: false,
    runs: 5,
    s1Runs: 10,
    s4Ms: 4500,
    s2bDelayMs: 5,
    bunBin: process.env.BUN_BIN || "",
  };
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (a === "--arms" && argv[i + 1]) cfg.arms = argv[++i].split(",").filter(Boolean);
    else if (a === "--scenarios" && argv[i + 1]) cfg.scenarios = argv[++i].split(",").filter(Boolean);
    else if (a === "--save") cfg.save = true;
    else if (a === "--runs" && argv[i + 1]) cfg.runs = Math.max(1, Number(argv[++i]) || 5);
    else if (a === "--s1-runs" && argv[i + 1]) cfg.s1Runs = Math.max(1, Number(argv[++i]) || 10);
    else if (a === "--s4-ms" && argv[i + 1]) cfg.s4Ms = Math.max(2000, Number(argv[++i]) || 4500);
    else if (a === "--s2b-delay-ms" && argv[i + 1]) cfg.s2bDelayMs = Number(argv[++i]) || 5;
    else if (a === "--bun" && argv[i + 1]) cfg.bunBin = argv[++i];
  }
  if (!cfg.bunBin) {
    for (const cand of ["bun", path.join(os.homedir(), ".bun/bin/bun"), "/opt/homebrew/bin/bun"]) {
      const r = spawnSync(cand, ["--version"], { encoding: "utf8" });
      if (r.status === 0) {
        cfg.bunBin = cand;
        break;
      }
    }
  }
  return cfg;
}

function median(vals) {
  if (!vals.length) return 0;
  const s = vals.slice().sort((a, b) => a - b);
  const mid = Math.floor(s.length / 2);
  return s.length % 2 === 1 ? s[mid] : (s[mid - 1] + s[mid]) / 2;
}

function toMiB(bytes) {
  return Number((bytes / (1024 * 1024)).toFixed(2));
}

function gitShortSha() {
  try {
    return execFileSync("git", ["rev-parse", "--short", "HEAD"], { cwd: REPO_ROOT, encoding: "utf8" }).trim();
  } catch {
    return "nogit";
  }
}

function bunVersion(bunBin) {
  try {
    return execFileSync(bunBin, ["--version"], { encoding: "utf8" }).trim();
  } catch {
    return "unknown";
  }
}

// --- OS-appropriate memory accounting (`phys_footprint` on macOS, `PSS` on Linux) ---
function measureLiveMemory(pids) {
  const live = pids.filter((p) => Number.isInteger(p) && p > 0);
  if (live.length === 0) return { primaryBytes: 0, rssBytes: 0, metric: "none", perPid: {} };

  if (process.platform === "darwin") {
    const args = [];
    for (const p of live) args.push("-p", String(p));
    args.push("-f", "bytes", "--noCategories");
    const fp = spawnSync("/usr/bin/footprint", args, { encoding: "utf8" });
    let primaryBytes = 0;
    let summaryBytes = 0;
    const perPid = {};
    if (fp.status === 0) {
      let curPid = "";
      for (const line of fp.stdout.split("\n")) {
        const pidM = line.match(/\[(\d+)\]:/);
        if (pidM) {
          curPid = pidM[1];
          continue;
        }
        const physM = line.match(/phys_footprint:\s+(\d+)\s+B/);
        if (physM && curPid) {
          const b = Number(physM[1]);
          perPid[curPid] = b;
          primaryBytes += b;
          continue;
        }
        const sumM = line.match(/Summary Footprint:\s+(\d+)\s+B/);
        if (sumM) {
          summaryBytes = Number(sumM[1]);
        }
      }
      if (summaryBytes > 0) {
        primaryBytes = summaryBytes;
      }
    }
    const ps = spawnSync("ps", ["-o", "rss=", "-p", live.join(",")], { encoding: "utf8" });
    let rssBytes = 0;
    if (ps.status === 0) {
      for (const line of ps.stdout.split("\n")) {
        const kb = Number(line.trim());
        if (Number.isFinite(kb) && kb > 0) rssBytes += kb * 1024;
      }
    }
    return { primaryBytes, rssBytes, metric: "phys_footprint", perPid };
  }

  // Linux fallback: `/proc/<pid>/smaps_rollup` PSS + RSS
  let primaryBytes = 0;
  let rssBytes = 0;
  const perPid = {};
  for (const p of live) {
    try {
      const txt = fs.readFileSync(`/proc/${p}/smaps_rollup`, "utf8");
      const pssM = txt.match(/^Pss:\s+(\d+)\s+kB/m);
      const rssM = txt.match(/^Rss:\s+(\d+)\s+kB/m);
      if (pssM) {
        const b = Number(pssM[1]) * 1024;
        perPid[String(p)] = b;
        primaryBytes += b;
      }
      if (rssM) rssBytes += Number(rssM[1]) * 1024;
    } catch {
      // process may have exited
    }
  }
  return { primaryBytes, rssBytes, metric: "pss", perPid };
}

function runTimed(bin, args, envExtra = {}) {
  return new Promise((resolve, reject) => {
    const t0 = process.hrtime.bigint();
    const isDarwin = process.platform === "darwin";
    const cmd = isDarwin ? "/usr/bin/time" : "/usr/bin/time";
    const cmdArgs = isDarwin ? ["-l", bin, ...args] : ["-v", bin, ...args];
    const ch = spawn(cmd, cmdArgs, {
      env: { ...process.env, ...envExtra },
      stdio: ["ignore", "pipe", "pipe"],
    });
    let stdout = "";
    let stderr = "";
    ch.stdout.on("data", (d) => {
      stdout += d.toString("utf8");
    });
    ch.stderr.on("data", (d) => {
      stderr += d.toString("utf8");
    });
    ch.on("error", reject);
    ch.on("close", (code) => {
      const wallMs = Number(process.hrtime.bigint() - t0) / 1e6;
      if (code !== 0) {
        reject(new Error(`Command failed (${code}): ${bin} ${args.join(" ")}\nstdout: ${stdout}\nstderr: ${stderr}`));
        return;
      }
      let peakFootprintBytes = 0;
      let maxRssBytes = 0;
      let userSec = 0;
      let sysSec = 0;
      if (isDarwin) {
        const fpM = stderr.match(/(\d+)\s+peak memory footprint/);
        const rssM = stderr.match(/(\d+)\s+maximum resident set size/);
        const cpuM = stderr.match(/([\d.]+)\s+real\s+([\d.]+)\s+user\s+([\d.]+)\s+sys/);
        if (fpM) peakFootprintBytes = Number(fpM[1]);
        if (rssM) maxRssBytes = Number(rssM[1]);
        if (cpuM) {
          userSec = Number(cpuM[2]);
          sysSec = Number(cpuM[3]);
        }
      } else {
        const rssM = stderr.match(/Maximum resident set size \(kbytes\):\s+(\d+)/);
        if (rssM) {
          maxRssBytes = Number(rssM[1]) * 1024;
          peakFootprintBytes = maxRssBytes;
        }
      }
      resolve({
        stdout: stdout.trim(),
        stderr,
        wallMs,
        peakFootprintBytes,
        maxRssBytes,
        cpuMs: (userSec + sysSec) * 1000,
      });
    });
  });
}

// --- Deterministic 5,000-file synthetic repo fixture (realistic ~95-line TS modules + .gitignore) ---
function createSyntheticRepo(repoDir) {
  fs.mkdirSync(repoDir, { recursive: true });
  fs.writeFileSync(
    path.join(repoDir, ".gitignore"),
    [
      "# Build & cache artifacts",
      "dist/",
      "node_modules/",
      "*.log",
      "*.tmp",
      "*.map",
      "!important.log",
      "pkg*/generated/**",
      "",
    ].join("\n"),
    "utf8",
  );
  // Seed a few ignored noise files so .gitignore filtering does real work
  fs.mkdirSync(path.join(repoDir, "dist"), { recursive: true });
  fs.writeFileSync(path.join(repoDir, "dist", "bundle.js"), "// ignored build output\n", "utf8");
  fs.writeFileSync(path.join(repoDir, "debug.log"), "ignored log\n", "utf8");

  const targetSnapshots = new Map();
  let idx = 0;
  for (let pkg = 0; pkg < 10; pkg++) {
    const pkgName = `pkg${String(pkg).padStart(2, "0")}`;
    for (let mod = 0; mod < 10; mod++) {
      const modName = `mod${String(mod).padStart(2, "0")}`;
      const dir = path.join(repoDir, pkgName, modName);
      fs.mkdirSync(dir, { recursive: true });
      for (let f = 0; f < 50; f++) {
        const fileName = `file${String(idx).padStart(4, "0")}.ts`;
        const rel = `${pkgName}/${modName}/${fileName}`;
        const lines = [
          `// synthetic module ${rel}`,
          `export interface Record_${idx} { id: number; name: string; score: number; tags: string[]; }`,
          `export const TOKEN_BUDGET_GUARD_${idx} = ${4096 + (idx % 2048)};`,
          `export function compute_${idx}(value: number): number {`,
        ];
        for (let k = 0; k < 64; k++) {
          lines.push(`  const step_${k} = ((value + ${k + 1}) * ${((idx + k) % 13) + 1}) | 0;`);
        }
        lines.push(`  return (step_0 ^ step_15 ^ step_31 ^ step_47 ^ step_63) | 0;`);
        lines.push(`}`);
        if (idx % 7 === 0) {
          lines.push(`export async function retryWithBackoff_${idx}(attempt: number): Promise<number> {`);
          lines.push(`  const delay = Math.min(5000, (1 << Math.min(attempt, 8)) * 25);`);
          lines.push(`  return delay + TOKEN_BUDGET_GUARD_${idx};`);
          lines.push(`}`);
        }
        lines.push(`export const MODULE_ID_${idx} = ${idx};`);
        const content = lines.join("\n") + "\n";
        fs.writeFileSync(path.join(dir, fileName), content, "utf8");
        if (idx % 100 === 0 && targetSnapshots.size < 50) {
          targetSnapshots.set(rel, content);
        }
        idx++;
      }
    }
  }
  return targetSnapshots;
}

function restoreRepoTargets(repoDir, snapshots) {
  for (const [rel, content] of snapshots.entries()) {
    fs.writeFileSync(path.join(repoDir, rel), content, "utf8");
  }
}

// --- Deterministic loopback mock Anthropic SSE LLM server ---
function buildS2aPayload(count = 25000) {
  const parts = [];
  for (let i = 0; i < count; i++) {
    const phase = i % 25;
    if (phase === 0) {
      parts.push(
        `event: content_block_delta\ndata: ${JSON.stringify({ type: "content_block_delta", index: 0, delta: { type: "text_delta", text: `## Step ${i}: Inspecting \`pkg0${i % 10}/mod0${(i >> 2) % 10}/file.ts\`\n` } })}\n\n`,
      );
    } else if (phase === 1) {
      parts.push(
        `event: content_block_delta\ndata: ${JSON.stringify({ type: "content_block_delta", index: 0, delta: { type: "text_delta", text: "```ts\n" } })}\n\n`,
      );
    } else if (phase >= 2 && phase <= 8) {
      parts.push(
        `event: content_block_delta\ndata: ${JSON.stringify({ type: "content_block_delta", index: 0, delta: { type: "text_delta", text: `export function step_${i}(acc: number): number { return (acc + ${i % 97}) | 0; } // token ${phase}\n` } })}\n\n`,
      );
    } else if (phase === 9) {
      parts.push(
        `event: content_block_delta\ndata: ${JSON.stringify({ type: "content_block_delta", index: 0, delta: { type: "text_delta", text: "```\n" } })}\n\n`,
      );
    } else if (phase >= 10 && phase <= 14) {
      parts.push(
        `event: content_block_delta\ndata: ${JSON.stringify({ type: "content_block_delta", index: 0, delta: { type: "thinking_delta", thinking: `checking invariants for turn ${i} and verifying bounds <= len ` } })}\n\n`,
      );
    } else if (phase === 15) {
      parts.push(
        `event: content_block_start\ndata: ${JSON.stringify({ type: "content_block_start", index: 1, content_block: { type: "tool_use", id: `toolu_${i}`, name: "Read" } })}\n\n`,
      );
    } else if (phase === 16) {
      parts.push(
        `event: content_block_delta\ndata: ${JSON.stringify({ type: "content_block_delta", index: 1, delta: { type: "input_json_delta", partial_json: `{"file_path":"pkg0${i % 10}/mod0${(i >> 3) % 10}/file000${i % 10}.ts",` } })}\n\n`,
      );
    } else if (phase === 17) {
      parts.push(
        `event: content_block_delta\ndata: ${JSON.stringify({ type: "content_block_delta", index: 1, delta: { type: "input_json_delta", partial_json: `"offset":${(i % 40) + 1},"limit":120}` } })}\n\n`,
      );
    } else if (phase === 18) {
      parts.push(
        `event: content_block_stop\ndata: ${JSON.stringify({ type: "content_block_stop", index: 1 })}\n\n`,
      );
    } else if (phase === 19) {
      parts.push(
        `: keepalive-${i}\ndata: ${JSON.stringify({ type: "content_block_delta", index: 0, delta: { type: "text_delta", text: "```diff\n@@ -12,2 +12,2 @@\n-const oldVal = 1;\n+const newVal = 2;\n```\n" } })}\n\n`,
      );
    } else {
      parts.push(
        `data: ${JSON.stringify({ type: "content_block_delta", index: 0, delta: { type: "text_delta", text: `Applying **verified** patch \`#${i}\` across workspace module.\n` } })}\r\n\r\n`,
      );
    }
  }
  return Buffer.from(parts.join(""), "utf8");
}

function buildS2bChunk() {
  const lines = [];
  for (let i = 0; i < 256; i++) {
    lines.push(
      `data: {"seq":${i},"payload":"streaming-backpressure-frame-0123456789abcdef-ghijklmnopqrstuvwxyz-${String(i).padStart(4, "0")}"}\n\n`,
    );
  }
  return Buffer.from(lines.join(""), "utf8");
}

async function startMockServer() {
  const s1Payload = Buffer.from(
    [
      `event: message_start\ndata: ${JSON.stringify({ type: "message_start", message: { id: "msg_1", model: "mock-claude-v1" } })}\n\n`,
      `event: content_block_delta\ndata: ${JSON.stringify({ type: "content_block_delta", index: 0, delta: { type: "text_delta", text: "Reading `pkg00/mod00/file0000.ts` to inspect header.\n" } })}\n\n`,
      `event: content_block_start\ndata: ${JSON.stringify({ type: "content_block_start", index: 1, content_block: { type: "tool_use", id: "toolu_1", name: "Read" } })}\n\n`,
      `event: content_block_delta\ndata: ${JSON.stringify({ type: "content_block_delta", index: 1, delta: { type: "input_json_delta", partial_json: '{"file_path":"pkg00/mod00/file0000.ts","offset":1,"limit":80}' } })}\n\n`,
      `event: content_block_stop\ndata: ${JSON.stringify({ type: "content_block_stop", index: 1 })}\n\n`,
      `data: [DONE]\n\n`,
    ].join(""),
    "utf8",
  );
  const s2aPayload = buildS2aPayload(25000);
  const s2bChunk = buildS2bChunk();
  const s4Payload = buildS2aPayload(1200);

  let activeMarkHandler = null;

  const server = http.createServer((req, res) => {
    const url = new URL(req.url || "/", "http://127.0.0.1");
    if (url.pathname === "/s1") {
      res.writeHead(200, { "Content-Type": "text/event-stream", Connection: "close" });
      res.end(s1Payload);
      return;
    }
    if (url.pathname === "/s2a") {
      res.writeHead(200, { "Content-Type": "text/event-stream", Connection: "close" });
      let off = 0;
      const chunkSz = 32768;
      function pump() {
        while (off < s2aPayload.length) {
          const end = Math.min(off + chunkSz, s2aPayload.length);
          const ok = res.write(s2aPayload.subarray(off, end));
          off = end;
          if (!ok) {
            res.once("drain", pump);
            return;
          }
        }
        res.end();
      }
      pump();
      return;
    }
    if (url.pathname === "/s2b") {
      const mb = Math.max(1, Number(url.searchParams.get("mb")) || 64);
      const useGzip = url.searchParams.get("gzip") === "1";
      const targetBytes = mb * 1024 * 1024;
      const headers = {
        "Content-Type": "text/event-stream",
        Connection: "close",
      };
      if (useGzip) headers["Content-Encoding"] = "gzip";
      res.writeHead(200, headers);

      const sink = useGzip
        ? zlib.createGzip({ level: 1, flush: zlib.constants.Z_SYNC_FLUSH })
        : res;
      if (useGzip) sink.pipe(res);

      let sent = 0;
      let aborted = false;
      res.on("close", () => {
        aborted = true;
      });
      function pump() {
        while (!aborted && sent < targetBytes) {
          const rem = targetBytes - sent;
          const slice = rem >= s2bChunk.length ? s2bChunk : s2bChunk.subarray(0, rem);
          sent += slice.length;
          const ok = sink.write(slice);
          if (!ok) {
            sink.once("drain", pump);
            return;
          }
        }
        if (!aborted) sink.end();
      }
      pump();
      return;
    }
    if (url.pathname === "/s4") {
      res.writeHead(200, { "Content-Type": "text/event-stream", Connection: "close" });
      let off = 0;
      const chunkSz = 16384;
      function pump() {
        while (off < s4Payload.length) {
          const end = Math.min(off + chunkSz, s4Payload.length);
          const ok = res.write(s4Payload.subarray(off, end));
          off = end;
          if (!ok) {
            res.once("drain", pump);
            return;
          }
        }
        res.end();
      }
      pump();
      return;
    }
    if (url.pathname === "/mark") {
      const phase = url.searchParams.get("phase") || "unknown";
      if (activeMarkHandler) {
        activeMarkHandler(phase);
      }
      res.writeHead(200, { "Content-Type": "text/plain", Connection: "close" });
      res.end("ok");
      return;
    }
    res.writeHead(404);
    res.end("not found");
  });

  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  const addr = server.address();
  return {
    url: `http://127.0.0.1:${addr.port}`,
    setMarkHandler(fn) {
      activeMarkHandler = fn;
    },
    close() {
      return new Promise((resolve) => server.close(resolve));
    },
  };
}

// --- Build all 5 isolated headless arms (measuring both cold --no-cache and warm rebuilds) ---
function buildArm(arm, buildDir, cfg) {
  const ibexBin = path.join(REPO_ROOT, "target/release/ibex");
  const ibexStub = path.join(REPO_ROOT, "target/release/ibex-stub");
  const ibexAotRt = path.join(REPO_ROOT, "target/release/libibex_standalone_aot_rt.a");
  const ibex3c = path.join(REPO_ROOT, "target/release/ibex3c");
  const outBin = path.join(buildDir, arm);
  const cacheDir = path.join(buildDir, `cache-${arm}`);
  fs.mkdirSync(cacheDir, { recursive: true, mode: 0o700 });
  fs.chmodSync(cacheDir, 0o700);
  const envWithCache = { ...process.env, IBEX_LEAF_CACHE_DIR: cacheDir };
  const t0 = process.hrtime.bigint();

  let r;
  let coldBuildMs = 0;
  let warmBuildMs = null;
  if (arm === "bun-aot-idiomatic") {
    r = spawnSync(cfg.bunBin, ["build", "--compile", path.join(__dirname, "entry-bun-idiomatic.ts"), "--outfile", outBin], {
      cwd: REPO_ROOT,
      encoding: "utf8",
    });
    coldBuildMs = Number((Number(process.hrtime.bigint() - t0) / 1e6).toFixed(1));
  } else if (arm === "bun-aot-emitted") {
    const emitDir = path.join(buildDir, "emitted");
    fs.mkdirSync(emitDir, { recursive: true });
    for (const k of ["sse_frame", "myers_diff", "fuzzy_rank", "grep_tui"]) {
      const er = spawnSync(
        ibex3c,
        ["--ibx", "--target", "js", "--contracts=boundary", path.join(__dirname, `kernels/${k}.ibx.ts`), "-o", path.join(emitDir, `${k}.js`)],
        { cwd: REPO_ROOT, encoding: "utf8" },
      );
      if (er.status !== 0) {
        throw new Error(`ibex3c emit failed for ${k}:\n${er.stdout}\n${er.stderr}`);
      }
    }
    const entryPath = path.join(buildDir, "entry-bun-emitted.ts");
    fs.writeFileSync(
      entryPath,
      [
        `import { createBunHostIO } from ${JSON.stringify(path.join(__dirname, "shims/io-bun.ts"))};`,
        `import { runHarness } from ${JSON.stringify(path.join(__dirname, "core/harness.ts"))};`,
        `import { scanSseFrames } from "./emitted/sse_frame.js";`,
        `import { hashLines, myersDiffLines } from "./emitted/myers_diff.js";`,
        `import { scoreFuzzyBatch } from "./emitted/fuzzy_rank.js";`,
        `import { grepLiteralLines, diffTerminalGrid } from "./emitted/grep_tui.js";`,
        `await runHarness(createBunHostIO(), { scanSseFrames, hashLines, myersDiffLines, scoreFuzzyBatch, grepLiteralLines, diffTerminalGrid });`,
        "",
      ].join("\n"),
      "utf8",
    );
    r = spawnSync(cfg.bunBin, ["build", "--compile", entryPath, "--outfile", outBin], {
      cwd: REPO_ROOT,
      encoding: "utf8",
    });
    coldBuildMs = Number((Number(process.hrtime.bigint() - t0) / 1e6).toFixed(1));
  } else if (arm === "ibex-interp" || arm === "ibex-leaves" || arm === "ibex-hybrid-128") {
    const baseArgs =
      arm === "ibex-interp"
        ? ["build", "--allow-all", "--profile", "sqlite", "--stub", ibexStub, path.join(__dirname, "entry-ibex.ts"), "-o", outBin]
        : arm === "ibex-leaves"
          ? ["build", "--allow-all", "--aot", "--aot-leaves-only", "--profile", "sqlite", "--aot-rt", ibexAotRt, path.join(__dirname, "entry-ibex.ts"), "-o", outBin]
          : [
              "build",
              "--allow-all",
              "--aot",
              "--aot-select",
              "auto",
              "--aot-text-budget-kb",
              "128",
              "--profile",
              "sqlite",
              "--aot-rt",
              ibexAotRt,
              path.join(__dirname, "entry-ibex.ts"),
              "-o",
              outBin,
            ];
    r = spawnSync(ibexBin, baseArgs, { cwd: REPO_ROOT, encoding: "utf8", env: envWithCache });
    coldBuildMs = Number((Number(process.hrtime.bigint() - t0) / 1e6).toFixed(1));
    if (r.status === 0) {
      const tw = process.hrtime.bigint();
      const rw = spawnSync(ibexBin, baseArgs, { cwd: REPO_ROOT, encoding: "utf8", env: envWithCache });
      if (rw.status !== 0) throw new Error(`Warm build failed for ${arm}:\n${rw.stdout}\n${rw.stderr}`);
      warmBuildMs = Number((Number(process.hrtime.bigint() - tw) / 1e6).toFixed(1));
    }
  } else {
    throw new Error(`Unknown arm: ${arm}`);
  }

  if (r.status !== 0) {
    throw new Error(`Build failed for ${arm}:\nstdout: ${r.stdout}\nstderr: ${r.stderr}`);
  }
  const sizeBytes = fs.statSync(outBin).size;
  return {
    bin: outBin,
    buildMs: coldBuildMs,
    coldBuildMs,
    warmBuildMs: warmBuildMs ?? coldBuildMs,
    sizeBytes,
    sizeMiB: toMiB(sizeBytes),
  };
}

// --- S3 runner with live turn10/turn300 external memory sampling ---
async function runS3WithMarks(bin, url, repoDir, dbPath, server, mcpScript) {
  if (fs.existsSync(dbPath)) fs.rmSync(dbPath, { force: true });
  for (const suf of ["-wal", "-shm"]) {
    if (fs.existsSync(dbPath + suf)) fs.rmSync(dbPath + suf, { force: true });
  }
  const marks = {};
  let childPid = 0;

  return await new Promise((resolve, reject) => {
    const t0 = process.hrtime.bigint();
    const args = [
      "--mode", "s3",
      "--url", url,
      "--repo", repoDir,
      "--db", dbPath,
      "--mcp-script", mcpScript,
      "--node-bin", process.execPath,
    ];
    const ch = spawn(bin, args, {
      stdio: ["ignore", "pipe", "pipe"],
    });
    childPid = ch.pid || 0;
    server.setMarkHandler((phase) => {
      marks[phase] = measureLiveMemory([childPid]);
    });
    let stdout = "";
    let stderr = "";
    ch.stdout.on("data", (d) => {
      stdout += d.toString("utf8");
    });
    ch.stderr.on("data", (d) => {
      stderr += d.toString("utf8");
    });
    ch.on("error", (err) => {
      server.setMarkHandler(null);
      reject(err);
    });
    ch.on("close", (code) => {
      server.setMarkHandler(null);
      const wallMs = Number(process.hrtime.bigint() - t0) / 1e6;
      if (code !== 0) {
        reject(new Error(`S3 failed (${code}) for ${bin}:\nstdout: ${stdout}\nstderr: ${stderr}`));
        return;
      }
      const parsed = JSON.parse(stdout.trim());
      const m10 = marks.turn10?.primaryBytes || 0;
      const m200 = marks.turn200?.primaryBytes || 0;
      resolve({
        ...parsed,
        outerWallMs: Number(wallMs.toFixed(2)),
        memMetric: marks.turn10?.metric || "none",
        turn10MemMiB: toMiB(m10),
        turn200MemMiB: toMiB(m200),
        driftMiB: toMiB(m200 - m10),
        turn10RssMiB: toMiB(marks.turn10?.rssBytes || 0),
        turn200RssMiB: toMiB(marks.turn200?.rssBytes || 0),
      });
    });
  });
}

// --- S4 fleet runner (`N=1` and `N=10` concurrent processes) ---
async function runS4Fleet(bin, url, repoDir, count, durationMs) {
  const procs = [];
  const childBufs = [];
  const readyPromises = [];
  const roles = count === 1 ? ["active"] : ["idle", "idle", "idle", "idle", "idle", "active", "active", "active", "active", "active"];

  for (let i = 0; i < count; i++) {
    const role = roles[i];
    const ch = spawn(
      bin,
      ["--mode", "s4", "--role", role, "--url", url, "--repo", repoDir, "--duration-ms", String(durationMs)],
      { stdio: ["ignore", "pipe", "pipe"] },
    );
    let stderr = "";
    let readyResolve;
    const readyP = new Promise((res, rej) => {
      readyResolve = res;
      ch.on("error", rej);
      ch.on("close", (code) => {
        if (code !== 0) rej(new Error(`S4 child exited ${code}: ${stderr}`));
      });
    });
    let seenReady = false;
    const rec = { role, stdout: "" };
    ch.stdout.on("data", (d) => {
      rec.stdout += d.toString("utf8");
      if (!seenReady && rec.stdout.includes("READY")) {
        seenReady = true;
        readyResolve();
      }
    });
    ch.stderr.on("data", (d) => {
      stderr += d.toString("utf8");
    });
    procs.push(ch);
    childBufs.push(rec);
    readyPromises.push(readyP);
  }

  await Promise.all(readyPromises);
  const pids = procs.map((p) => p.pid).filter(Boolean);

  // Sample live fleet memory 3 times during active streaming window and take peak
  let bestPrimary = 0;
  let bestRss = 0;
  let metric = "phys_footprint";
  for (const waitMs of [800, 1000, 1000]) {
    await new Promise((r) => setTimeout(r, waitMs));
    const snap = measureLiveMemory(pids);
    metric = snap.metric;
    if (snap.primaryBytes > bestPrimary) bestPrimary = snap.primaryBytes;
    if (snap.rssBytes > bestRss) bestRss = snap.rssBytes;
  }

  // Wait cleanly for all children to finish and verify active tab streaming work + parity
  await Promise.all(
    procs.map(
      (ch) =>
        new Promise((res) => {
          if (ch.exitCode !== null) res();
          else ch.once("close", res);
        }),
    ),
  );
  let activeEventsTotal = 0;
  let lastFnv = "";
  for (const rec of childBufs) {
    const jsonLine = rec.stdout
      .split("\n")
      .map((l) => l.trim())
      .filter((l) => l.startsWith("{"))
      .pop();
    if (!jsonLine) {
      throw new Error(`S4 child (${rec.role}) produced no JSON summary: ${rec.stdout}`);
    }
    const parsed = JSON.parse(jsonLine);
    if (rec.role === "active") {
      if (!(parsed.totalEvents > 0 && parsed.totalBytes > 0)) {
        throw new Error(`S4 active tab did 0 work: ${jsonLine}`);
      }
      activeEventsTotal += parsed.totalEvents;
      if (!lastFnv) lastFnv = parsed.lastFnv || "";
      else if (parsed.lastFnv && parsed.lastFnv !== lastFnv) {
        throw new Error(`S4 active tab FNV mismatch: ${lastFnv} vs ${parsed.lastFnv}`);
      }
    }
  }
  return {
    n: count,
    metric,
    primaryMiB: toMiB(bestPrimary),
    rssMiB: toMiB(bestRss),
    activeEventsTotal,
    lastFnv,
  };
}

function assertParity(results, scenarioKey, extractDigest) {
  const seen = new Map();
  for (const [arm, res] of Object.entries(results)) {
    const d = extractDigest(res);
    if (d) seen.set(arm, d);
  }
  const uniq = new Set(seen.values());
  if (uniq.size > 1) {
    const detail = Array.from(seen.entries())
      .map(([a, d]) => `  ${a}: ${d}`)
      .join("\n");
    throw new Error(`SHA-256 PARITY MISMATCH in ${scenarioKey}:\n${detail}`);
  }
}

function printSummaryTable(report) {
  const arms = Object.keys(report.arms);
  console.log("\n=== LLP 0025 Coding-Harness Benchmark Scorecard ===");
  console.log(`Host: ${report.meta.platform}/${report.meta.arch} | git: ${report.meta.gitSha} | bun: ${report.meta.bunVersion} | mem metric: ${report.meta.memMetric}`);
  console.log("");

  const header = [
    "Arm".padEnd(18),
    "Size".padStart(7),
    "Build C/W".padStart(12),
    "S1 ms".padStart(7),
    "S2a scan".padStart(9),
    "S2a wall".padStart(9),
    "S2b 64/128".padStart(13),
    "S2b gz 64/128".padStart(14),
    "S3 ms".padStart(8),
    "S3 drift".padStart(9),
    "S4 N=1".padStart(8),
    "S4 N=10".padStart(8),
    "Delta/tab".padStart(9),
  ].join(" | ");
  console.log(header);
  console.log("-".repeat(header.length));

  for (const arm of arms) {
    const a = report.arms[arm];
    const size = `${a.build.sizeMiB.toFixed(2)}M`;
    const bld =
      a.build.warmBuildMs !== a.build.coldBuildMs
        ? `${Math.round(a.build.coldBuildMs)}/${Math.round(a.build.warmBuildMs)}`
        : `${Math.round(a.build.coldBuildMs)}ms`;
    const s1 = a.s1 ? `${a.s1.medianWallMs.toFixed(1)}` : "-";
    const s2a = a.s2a ? `${a.s2a.totalCpuMs.toFixed(1)}ms` : "-";
    const s2aw = a.s2a ? `${a.s2a.wallMs.toFixed(1)}ms` : "-";
    const s2bP = a.s2b ? `${a.s2b.plain64.peakFootprintMiB}/${a.s2b.plain128.peakFootprintMiB}M` : "-";
    const s2bG = a.s2b ? `${a.s2b.gzip64.peakFootprintMiB}/${a.s2b.gzip128.peakFootprintMiB}M` : "-";
    const s3 = a.s3 ? `${a.s3.totalMs.toFixed(0)}ms` : "-";
    const s3d = a.s3 ? `${a.s3.driftMiB >= 0 ? "+" : ""}${a.s3.driftMiB}M` : "-";
    const s4_1 = a.s4 ? `${a.s4.n1.primaryMiB}M` : "-";
    const s4_10 = a.s4 ? `${a.s4.n10.primaryMiB}M` : "-";
    const s4_d = a.s4 ? `${a.s4.perTabDeltaMiB}M` : "-";
    console.log(
      [
        arm.padEnd(18),
        size.padStart(7),
        bld.padStart(12),
        s1.padStart(7),
        s2a.padStart(9),
        s2aw.padStart(9),
        s2bP.padStart(13),
        s2bG.padStart(14),
        s3.padStart(8),
        s3d.padStart(9),
        s4_1.padStart(8),
        s4_10.padStart(8),
        s4_d.padStart(9),
      ].join(" | "),
    );
  }
  console.log("");

  if (arms.some((k) => report.arms[k].s3)) {
    console.log("S3 Phase Breakdown (ms):");
    const ph = ["Arm".padEnd(18), "Fuzzy".padStart(8), "Grep".padStart(8), "Diff".padStart(8), "Spawn+MCP".padStart(10), "SQLite".padStart(8), "Resume".padStart(8), "Total".padStart(8)].join(" | ");
    console.log(ph);
    console.log("-".repeat(ph.length));
    for (const arm of arms) {
      const s3 = report.arms[arm].s3;
      if (!s3) continue;
      console.log(
        [
          arm.padEnd(18),
          String(s3.fuzzyMs.toFixed(1)).padStart(8),
          String((s3.grepMs ?? 0).toFixed(1)).padStart(8),
          String(s3.diffMs.toFixed(1)).padStart(8),
          String(s3.spawnMs.toFixed(1)).padStart(10),
          String(s3.sqliteMs.toFixed(1)).padStart(8),
          String(s3.resumeMs.toFixed(1)).padStart(8),
          String(s3.totalMs.toFixed(1)).padStart(8),
        ].join(" | "),
      );
    }
    console.log("");
  }
}

async function main() {
  const cfg = parseFlags(process.argv.slice(2));
  const workDir = fs.mkdtempSync(path.join(os.tmpdir(), "ibex-0025-bench-"));
  const buildDir = path.join(workDir, "bins");
  const repoDir = path.join(workDir, "repo5k");
  fs.mkdirSync(buildDir, { recursive: true });

  console.log(`Preparing 5,000-file synthetic repo in ${repoDir}...`);
  const targetSnapshots = createSyntheticRepo(repoDir);
  const server = await startMockServer();

  const report = {
    meta: {
      timestamp: new Date().toISOString(),
      gitSha: gitShortSha(),
      platform: process.platform,
      arch: process.arch,
      cpus: os.cpus()[0]?.model || "unknown",
      bunVersion: bunVersion(cfg.bunBin),
      memMetric: process.platform === "darwin" ? "phys_footprint" : "pss",
      runs: cfg.runs,
      s1Runs: cfg.s1Runs,
      s4Ms: cfg.s4Ms,
    },
    arms: {},
  };

  try {
    for (const arm of cfg.arms) {
      console.log(`\n[build] ${arm}...`);
      const build = buildArm(arm, buildDir, cfg);
      console.log(`  built ${build.sizeMiB} MiB in ${build.coldBuildMs} ms cold / ${build.warmBuildMs} ms warm`);
      const armRes = { build };

      if (cfg.scenarios.includes("s1")) {
        restoreRepoTargets(repoDir, targetSnapshots);
        const walls = [];
        const fps = [];
        const rsss = [];
        let digestSha256 = "";
        for (let i = 0; i < cfg.s1Runs; i++) {
          const r = await runTimed(build.bin, ["--mode", "s1", "--url", server.url, "--repo", repoDir]);
          const j = JSON.parse(r.stdout);
          if (!digestSha256) digestSha256 = j.digestSha256;
          else if (digestSha256 !== j.digestSha256) throw new Error(`S1 non-deterministic digest in ${arm}`);
          walls.push(r.wallMs);
          fps.push(r.peakFootprintBytes);
          rsss.push(r.maxRssBytes);
        }
        armRes.s1 = {
          runs: cfg.s1Runs,
          medianWallMs: Number(median(walls).toFixed(2)),
          minWallMs: Number(Math.min(...walls).toFixed(2)),
          peakFootprintMiB: toMiB(median(fps)),
          maxRssMiB: toMiB(median(rsss)),
          digestSha256,
        };
        console.log(`  [S1] median=${armRes.s1.medianWallMs} ms | footprint=${armRes.s1.peakFootprintMiB} MiB`);
      }

      if (cfg.scenarios.includes("s2a")) {
        const samples = [];
        for (let i = 0; i < cfg.runs; i++) {
          const r = await runTimed(build.bin, ["--mode", "s2a", "--url", server.url]);
          const j = JSON.parse(r.stdout);
          if (samples.length > 0 && j.digestSha256 !== samples[0].digestSha256) {
            throw new Error(`S2a non-deterministic digest in ${arm}`);
          }
          samples.push({
            ...j,
            outerWallMs: Number(r.wallMs.toFixed(2)),
            procCpuMs: Number(r.cpuMs.toFixed(1)),
            peakFootprintMiB: toMiB(r.peakFootprintBytes),
            maxRssMiB: toMiB(r.maxRssBytes),
          });
        }
        const walls = samples.map((s) => s.wallMs);
        const cpus = samples.map((s) => s.totalCpuMs);
        armRes.s2a = {
          ...samples[0],
          runs: cfg.runs,
          totalCpuMs: Number(median(cpus).toFixed(2)),
          minCpuMs: Number(Math.min(...cpus).toFixed(2)),
          maxCpuMs: Number(Math.max(...cpus).toFixed(2)),
          wallMs: Number(median(walls).toFixed(2)),
          minWallMs: Number(Math.min(...walls).toFixed(2)),
          maxWallMs: Number(Math.max(...walls).toFixed(2)),
          p50Ms: Number(median(samples.map((s) => s.p50Ms)).toFixed(4)),
          p95Ms: Number(median(samples.map((s) => s.p95Ms)).toFixed(4)),
          p99Ms: Number(median(samples.map((s) => s.p99Ms)).toFixed(4)),
          outerWallMs: Number(median(samples.map((s) => s.outerWallMs)).toFixed(2)),
          procCpuMs: Number(median(samples.map((s) => s.procCpuMs)).toFixed(1)),
          peakFootprintMiB: Number(median(samples.map((s) => s.peakFootprintMiB)).toFixed(2)),
          maxRssMiB: Number(median(samples.map((s) => s.maxRssMiB)).toFixed(2)),
        };
        console.log(
          `  [S2a x${cfg.runs}] events=${armRes.s2a.events} | scan=${armRes.s2a.totalCpuMs} ms (p50=${armRes.s2a.p50Ms}, p99=${armRes.s2a.p99Ms}) | wall=${armRes.s2a.wallMs} ms [${armRes.s2a.minWallMs}..${armRes.s2a.maxWallMs}] | footprint=${armRes.s2a.peakFootprintMiB} MiB`,
        );
      }

      if (cfg.scenarios.includes("s2b")) {
        const cases = [
          { key: "plain64", mb: 64, gzip: false },
          { key: "plain128", mb: 128, gzip: false },
          { key: "gzip64", mb: 64, gzip: true },
          { key: "gzip128", mb: 128, gzip: true },
        ];
        armRes.s2b = {};
        for (const c of cases) {
          const args = ["--mode", "s2b", "--url", server.url, "--mb", String(c.mb), "--delay-ms", String(cfg.s2bDelayMs)];
          if (c.gzip) args.push("--gzip");
          const r = await runTimed(build.bin, args);
          const j = JSON.parse(r.stdout);
          armRes.s2b[c.key] = {
            ...j,
            peakFootprintMiB: toMiB(r.peakFootprintBytes),
            maxRssMiB: toMiB(r.maxRssBytes),
          };
        }
        armRes.s2b.plainRatio128Over64 = Number(
          (armRes.s2b.plain128.peakFootprintMiB / Math.max(0.01, armRes.s2b.plain64.peakFootprintMiB)).toFixed(2),
        );
        armRes.s2b.gzipRatio128Over64 = Number(
          (armRes.s2b.gzip128.peakFootprintMiB / Math.max(0.01, armRes.s2b.gzip64.peakFootprintMiB)).toFixed(2),
        );
        console.log(
          `  [S2b] plain 64/128=${armRes.s2b.plain64.peakFootprintMiB}/${armRes.s2b.plain128.peakFootprintMiB} MiB (${armRes.s2b.plainRatio128Over64}x) | gzip 64/128=${armRes.s2b.gzip64.peakFootprintMiB}/${armRes.s2b.gzip128.peakFootprintMiB} MiB (${armRes.s2b.gzipRatio128Over64}x)`,
        );
      }

      if (cfg.scenarios.includes("s3")) {
        const mcpScript = path.join(__dirname, "core/mcp_worker.mjs");
        const samples = [];
        for (let i = 0; i < cfg.runs; i++) {
          restoreRepoTargets(repoDir, targetSnapshots);
          const dbPath = path.join(workDir, `session-${arm}-${i}.db`);
          const s3r = await runS3WithMarks(build.bin, server.url, repoDir, dbPath, server, mcpScript);
          if (samples.length > 0 && s3r.digestSha256 !== samples[0].digestSha256) {
            throw new Error(`S3 non-deterministic digest in ${arm}`);
          }
          samples.push(s3r);
        }
        restoreRepoTargets(repoDir, targetSnapshots);
        const totals = samples.map((s) => s.totalMs);
        armRes.s3 = {
          ...samples[0],
          runs: cfg.runs,
          fuzzyMs: Number(median(samples.map((s) => s.fuzzyMs)).toFixed(2)),
          grepMs: Number(median(samples.map((s) => s.grepMs ?? 0)).toFixed(2)),
          diffMs: Number(median(samples.map((s) => s.diffMs)).toFixed(2)),
          spawnMs: Number(median(samples.map((s) => s.spawnMs)).toFixed(2)),
          sqliteMs: Number(median(samples.map((s) => s.sqliteMs)).toFixed(2)),
          resumeMs: Number(median(samples.map((s) => s.resumeMs)).toFixed(2)),
          totalMs: Number(median(totals).toFixed(2)),
          minTotalMs: Number(Math.min(...totals).toFixed(2)),
          maxTotalMs: Number(Math.max(...totals).toFixed(2)),
          outerWallMs: Number(median(samples.map((s) => s.outerWallMs)).toFixed(2)),
          turn10MemMiB: Number(median(samples.map((s) => s.turn10MemMiB)).toFixed(2)),
          turn200MemMiB: Number(median(samples.map((s) => s.turn200MemMiB)).toFixed(2)),
          driftMiB: Number(median(samples.map((s) => s.driftMiB)).toFixed(2)),
          turn10RssMiB: Number(median(samples.map((s) => s.turn10RssMiB)).toFixed(2)),
          turn200RssMiB: Number(median(samples.map((s) => s.turn200RssMiB)).toFixed(2)),
        };
        console.log(
          `  [S3 x${cfg.runs}] median=${armRes.s3.totalMs} ms [${armRes.s3.minTotalMs}..${armRes.s3.maxTotalMs}] (fuzzy=${armRes.s3.fuzzyMs}, grep=${armRes.s3.grepMs}, diff=${armRes.s3.diffMs}, spawn+mcp=${armRes.s3.spawnMs}, sqlite=${armRes.s3.sqliteMs}, resume=${armRes.s3.resumeMs}) | mem turn10->300=${armRes.s3.turn10MemMiB}->${armRes.s3.turn200MemMiB} MiB`,
        );
      }

      if (cfg.scenarios.includes("s4")) {
        restoreRepoTargets(repoDir, targetSnapshots);
        const n1 = await runS4Fleet(build.bin, server.url, repoDir, 1, cfg.s4Ms);
        const n10 = await runS4Fleet(build.bin, server.url, repoDir, 10, cfg.s4Ms);
        const perTabDeltaMiB = Number(((n10.primaryMiB - n1.primaryMiB) / 9).toFixed(2));
        armRes.s4 = { n1, n10, perTabDeltaMiB };
        console.log(
          `  [S4] N=1: ${n1.primaryMiB} MiB (rss ${n1.rssMiB}) | N=10: ${n10.primaryMiB} MiB (rss ${n10.rssMiB}) | delta/tab=${perTabDeltaMiB} MiB`,
        );
      }

      report.arms[arm] = armRes;
    }

    // Verify 100% SHA-256 parity across all arms before printing/saving!
    if (cfg.scenarios.includes("s1")) assertParity(report.arms, "S1", (a) => a.s1?.digestSha256);
    if (cfg.scenarios.includes("s2a")) assertParity(report.arms, "S2a", (a) => a.s2a?.digestSha256);
    if (cfg.scenarios.includes("s2b")) {
      for (const k of ["plain64", "plain128", "gzip64", "gzip128"]) {
        assertParity(report.arms, `S2b:${k}`, (a) => a.s2b?.[k]?.digestSha256);
      }
    }
    if (cfg.scenarios.includes("s3")) assertParity(report.arms, "S3", (a) => a.s3?.digestSha256);
    if (cfg.scenarios.includes("s4")) assertParity(report.arms, "S4", (a) => a.s4?.n1?.lastFnv);
    console.log("\n[PARITY] 100% SHA-256 bit-exact parity verified across all arms!");

    printSummaryTable(report);

    if (cfg.save) {
      const histDir = path.join(__dirname, "history");
      fs.mkdirSync(histDir, { recursive: true });
      const dateStr = new Date().toISOString().slice(0, 10);
      const outFile = path.join(histDir, `${dateStr}-${report.meta.gitSha}.json`);
      fs.writeFileSync(outFile, JSON.stringify(report, null, 2) + "\n", "utf8");
      console.log(`Saved scorecard to ${outFile}`);
    }
  } finally {
    await server.close();
    fs.rmSync(workDir, { recursive: true, force: true });
  }
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
