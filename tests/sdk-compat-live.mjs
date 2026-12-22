#!/usr/bin/env node
// Opt-in live npm SDK compatibility smoke runner for `ibex-standalone`.
//
// Run the unmodified Pi CLI against a local model under explicit grants.
// The SDK and npm fixtures use --allow-all and synthetic data. --build
// requires both a standalone stub and the native runtime archive.
//
//   node tests/sdk-compat-live.mjs
//   node tests/sdk-compat-live.mjs --build       (stub and --aot-leaves-only)
//   node tests/sdk-compat-live.mjs --aot-all     (stub and full C11 AOT)

import assert from "node:assert/strict";
import { once } from "node:events";
import { createServer } from "node:http";
import { promisify } from "node:util";
import { execFile, execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";

const REPO = path.resolve(import.meta.dirname, "..");
const IBEX = process.env.IBEX_BIN || path.join(REPO, "target/release/ibex");
const FULL_AOT = process.argv.includes("--aot-all");
const DO_BUILD = FULL_AOT || process.argv.includes("--build");
const STUB = process.env.IBEX_STUB || path.join(REPO, "target/release/ibex-stub");
const AOT_RT = process.env.IBEX_AOT_RT || path.join(REPO, "target/release/libibex_standalone_aot_rt.a");

if (!fs.existsSync(IBEX)) {
  console.error(`missing ibex binary at ${IBEX}; build with: cargo build --release --bin ibex --features net,sqlite`);
  process.exit(2);
}

const tmp = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "ibex-live-sdk-")));
const cleanup = () => fs.rmSync(tmp, { recursive: true, force: true });

function install(installer, cwd) {
  execFileSync(installer, ["install", "--ignore-scripts"], { cwd, stdio: "inherit" });
}

// @ref LLP 0019.004#4-what-a-grant-buys — no inherited home, credentials or general writes.
async function replayPi(installer) {
  const root = path.join(tmp, "pi");
  const cwd = path.join(root, "work");
  const home = path.join(root, "home");
  const agent = path.join(home, ".pi", "agent");
  fs.mkdirSync(agent, { recursive: true });
  fs.mkdirSync(cwd);
  fs.writeFileSync(path.join(root, "package.json"), JSON.stringify({
    private: true, dependencies: { "@earendil-works/pi-coding-agent": "1.10.0" },
  }));
  install(installer, root);
  const deps = path.join(root, "node_modules");
  const cli = path.join(deps, "@earendil-works/pi-coding-agent/dist/cli.js");
  const state = ["auth.json", "models-store.json"];
  for (const name of state) fs.writeFileSync(path.join(agent, name), "{}", { mode: 0o600 });
  const locks = [...state, "trust.json"].map(name => path.join(agent, name + ".lock"));
  const file = path.join(cwd, "math.js");
  const sibling = path.join(cwd, "other.js");
  const before = "export const twice = n => n + 2;\n";
  const after = before.replace("+", "*");
  for (const p of [file, sibling]) fs.writeFileSync(p, before);
  const edits = [{ oldText: "n + 2", newText: "n * 2" }];
  const steps = [
    ["read", { path: "math.js" }], ["edit", { path: "math.js", edits }],
    ["read", { path: "math.js" }], ["edit", { path: "other.js", edits }],
  ];
  const replies = [];
  const server = createServer(async (req, res) => {
    try {
      let body = "";
      for await (const part of req) body += part;
      const { model, messages } = JSON.parse(body);
      const tools = messages.filter(m => m.role === "tool");
      const i = tools.length;
      assert.equal(req.url, "/v1/chat/completions");
      assert.equal(model, "local");
      assert.equal(i, replies.length);
      assert.ok(i <= steps.length);
      replies.push(tools.at(-1)?.content);
      const delta = i === steps.length ? { content: "Replay complete." } : {
        tool_calls: [{ index: 0, id: "call_" + i, type: "function",
          function: { name: steps[i][0], arguments: JSON.stringify(steps[i][1]) } }],
      };
      res.writeHead(200, { "Content-Type": "text/event-stream" });
      for (const d of [{ role: "assistant" }, delta, {}]) {
        const finish_reason = d === delta || d.role ? null : delta.content ? "stop" : "tool_calls";
        const chunk = { id: "turn" + i, object: "chat.completion.chunk", created: 1700000000, model,
          choices: [{ index: 0, delta: d, finish_reason }] };
        res.write("data: " + JSON.stringify(chunk) + "\n\n");
      }
      res.end("data: [DONE]\n\n");
    } catch (err) {
      res.writeHead(400).end(String(err));
    }
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  try {
    const peer = "127.0.0.1:" + server.address().port;
    fs.writeFileSync(path.join(agent, "models.json"), JSON.stringify({ providers: { replay: {
      baseUrl: "http://" + peer + "/v1", api: "openai-completions", apiKey: "offline", models: [{ id: "local" }],
    } } }));
    const env = { HOME: home, PI_CODING_AGENT_DIR: agent, PI_SKIP_VERSION_CHECK: "1", NO_COLOR: "1" };
    const run = promisify(execFile)(IBEX, [
      "--allow-import=" + deps + "/", "--allow-read=" + deps + "/", "--allow-read=" + home + "/",
      "--allow-read=" + cwd + "/", "--allow-write=" + file, "--allow-connect=" + peer,
      ...locks.map(lock => "--allow-lock-dir=" + lock),
      "--allow-os=release", "--allow-signal-watch", "--allow-stdin", ...Object.keys(env).map(k => "--allow-env=" + k),
      cli, "--api-key", "offline", "--model", "replay/local", "--mode", "json", "--tools", "read,edit",
      "--no-session", "--no-extensions", "--no-context-files", "--no-skills", "--no-prompt-templates",
      "--no-themes", "-p", "Read math.js, fix twice, read it back, then try the same edit in other.js.",
    ], { cwd, env, timeout: 120000, killSignal: "SIGKILL" });
    run.child.stdin.end();
    const { stdout, stderr } = await run;
    assert.equal(stderr, "");
    for (const lock of locks) assert.ok(!fs.existsSync(lock), "leaked " + lock);
    assert.equal(replies.length, steps.length + 1);
    assert.equal(replies[1], before);
    assert.equal(replies[3], after);
    assert.match(replies[4], /ERR_ACCESS_DENIED/);
    assert.equal(fs.readFileSync(file, "utf8"), after);
    assert.equal(fs.readFileSync(sibling, "utf8"), before);
    assert.match(stdout, /Replay complete\./);
  } finally {
    server.close();
    server.closeAllConnections();
  }
}

try {
  fs.writeFileSync(
    path.join(tmp, "package.json"),
    JSON.stringify(
      {
        name: "ibex-live-sdk-compat",
        private: true,
        type: "module",
        dependencies: {
          "@anthropic-ai/sdk": "1.18.0",
          "openai": "7.71.0",
          "@modelcontextprotocol/sdk": "1.32.2",
          "zod": "4.6.7",
          "hono": "5.0.0",
          "ai": "7.1.4",
          "@ai-sdk/openai": "4.0.133",
          "commander": "15.1.0",
          "picocolors": "1.1.1",
          "csv-parse": "7.0.3",
          "dotenv": "18.0.10",
          "jose": "6.3.1",
          "p-limit": "7.3.3",
          "semver": "7.8.6",
          "ws": "8.23.3",
          "yaml": "2.9.1",
          "diff": "9.0.0",
          "minimatch": "11.0.12",
        },
      },
      null,
      2,
    ),
  );

  const installer = process.env.SDK_INSTALLER || "bun";
  install(installer, tmp);

  const cases = {
    "config.ts": String.raw`
import {parse as yaml} from 'yaml';
import {parse as dotenv} from 'dotenv';
import semver from 'semver';
import limit from 'p-limit';
import {parse} from 'csv-parse';
import {Readable} from 'node:stream';
import {pipeline} from 'node:stream/promises';
const range = yaml("engines: {node: '>=22'}").engines.node;
const pool = limit(2);
const env = dotenv("SKIP=21.1.0\nPIN='26.7.0'");
const items = await Promise.all([env.SKIP,env.PIN].map(v=>pool(()=>semver.satisfies(v,range))));
const rows = [];
await pipeline(Readable.from(["name,count\r\n\"two,", " pieces\",42\r\n"]),parse({columns:true}),async records => {
  for await (const record of records) rows.push(record);
});
console.log(JSON.stringify({ok: !items[0] && items[1] && rows.length === 1 && rows[0].name==="two, pieces" && rows[0].count==="42"}));
`,
    "token.ts": String.raw`
import { SignJWT, jwtVerify } from "jose";
const key = new Uint8Array(32).fill(9);
const token = await new SignJWT({ count: 42 }).setProtectedHeader({ alg: "HS256" }).setIssuer("local").sign(key);
const { payload } = await jwtVerify(token,key,{issuer:"local"});
const invalid = await jwtVerify(token,key,{issuer:"other"}).then(()=>false,err=>err.code==="ERR_JWT_CLAIM_VALIDATION_FAILED");
console.log(JSON.stringify({ok:payload.count === 42 && invalid}));
`,
    "socket.ts": String.raw`
import WebSocket, { WebSocketServer } from 'ws';
import { once } from 'node:events';
const server = new WebSocketServer({host:'127.0.0.1',port:Number(process.argv[2] || 0),perMessageDeflate:false});
server.on('connection',sock=>sock.on('message', msg=>sock.send(msg)));
await once(server,'listening');
const ws = new WebSocket('ws://127.0.0.1:'+server.address().port, {perMessageDeflate:false});
await once(ws,'open');
ws.send("ping");
const [msg] = await once(ws,'message');
ws.close();
await once(ws,'close');
await new Promise(resolve=>server.close(resolve));
console.log(JSON.stringify({ok:msg.toString()==='ping'}));
`,
    "zod.ts": `
import { z } from "zod";
const S = z.object({ id: z.string().min(1), count: z.number().int().default(1) });
const ok = S.parse({ id: "a" });
const bad = S.safeParse({ id: "" });
console.log(JSON.stringify({ ok: ok.count === 1 && !bad.success }));
`,
    "anthropic.ts": `
import Anthropic from "@anthropic-ai/sdk";
const srv = Ibex.serve({
  port: Number(process.argv[2] || 0), hostname: "127.0.0.1",
  async fetch(req) {
    const body = await req.json();
    if (body.stream) {
      const enc = new TextEncoder();
      const evs = [
        \`event: message_start\\ndata: \${JSON.stringify({ type: "message_start", message: { id: "m1", type: "message", role: "assistant", model: body.model, content: [], stop_reason: null, stop_sequence: null, usage: { input_tokens: 5, output_tokens: 1 } } })}\\n\\n\`,
        \`event: content_block_start\\ndata: \${JSON.stringify({ type: "content_block_start", index: 0, content_block: { type: "text", text: "" } })}\\n\\n\`,
        \`event: content_block_delta\\ndata: \${JSON.stringify({ type: "content_block_delta", index: 0, delta: { type: "text_delta", text: "ok-ant" } })}\\n\\n\`,
        \`event: content_block_stop\\ndata: \${JSON.stringify({ type: "content_block_stop", index: 0 })}\\n\\n\`,
        \`event: message_delta\\ndata: \${JSON.stringify({ type: "message_delta", delta: { stop_reason: "end_turn", stop_sequence: null }, usage: { output_tokens: 2 } })}\\n\\n\`,
        \`event: message_stop\\ndata: \${JSON.stringify({ type: "message_stop" })}\\n\\n\`,
      ];
      let i = 0;
      return new Response(new ReadableStream({ pull(c) { if (i >= evs.length) { c.close(); return; } c.enqueue(enc.encode(evs[i++])); } }), { headers: { "content-type": "text/event-stream" } });
    }
    return Response.json({ id: "m0", type: "message", role: "assistant", model: body.model, content: [{ type: "text", text: "sync" }], stop_reason: "end_turn", stop_sequence: null, usage: { input_tokens: 3, output_tokens: 1 } });
  },
});
try {
  const c = new Anthropic({ apiKey: "sk-test", baseURL: srv.url.slice(0, -1), maxRetries: 0 });
  const m = await c.messages.create({ model: "claude-sonnet-4-6", max_tokens: 16, messages: [{ role: "user", content: "hi" }] });
  const st = c.messages.stream({ model: "claude-sonnet-4-6", max_tokens: 16, messages: [{ role: "user", content: "hi" }] });
  const fin = await st.finalMessage();
  console.log(JSON.stringify({ ok: m.content[0].type === "text" && fin.content[0].type === "text" && fin.content[0].text === "ok-ant" }));
} finally { await srv.stop(true); }
`,
    "openai.ts": `
import OpenAI from "openai";
const srv = Ibex.serve({
  port: Number(process.argv[2] || 0), hostname: "127.0.0.1",
  async fetch(req) {
    const body = await req.json();
    if (body.stream) {
      const enc = new TextEncoder();
      const evs = [
        \`data: \${JSON.stringify({ id: "c1", object: "chat.completion.chunk", created: 1, model: body.model, choices: [{ index: 0, delta: { content: "ok-oai" }, finish_reason: null }] })}\\n\\n\`,
        \`data: \${JSON.stringify({ id: "c1", object: "chat.completion.chunk", created: 1, model: body.model, choices: [{ index: 0, delta: {}, finish_reason: "stop" }] })}\\n\\n\`,
        "data: [DONE]\\n\\n",
      ];
      let i = 0;
      return new Response(new ReadableStream({ pull(c) { if (i >= evs.length) { c.close(); return; } c.enqueue(enc.encode(evs[i++])); } }), { headers: { "content-type": "text/event-stream" } });
    }
    return Response.json({ id: "c0", object: "chat.completion", created: 1, model: body.model, choices: [{ index: 0, message: { role: "assistant", content: "sync" }, finish_reason: "stop" }] });
  },
});
try {
  const c = new OpenAI({ apiKey: "sk-test", baseURL: srv.url + "v1", maxRetries: 0 });
  const r = await c.chat.completions.create({ model: "gpt-4o-mini", stream: true, messages: [{ role: "user", content: "hi" }] });
  let s = "";
  for await (const ch of r) s += ch.choices[0]?.delta?.content ?? "";
  console.log(JSON.stringify({ ok: s === "ok-oai" }));
} finally { await srv.stop(true); }
`,
    "mcp_sse.ts": `
import { McpServer } from "@modelcontextprotocol/sdk/server/mcp.js";
import { WebStandardStreamableHTTPServerTransport } from "@modelcontextprotocol/sdk/server/webStandardStreamableHttp.js";
import { Client } from "@modelcontextprotocol/sdk/client/index.js";
import { StreamableHTTPClientTransport } from "@modelcontextprotocol/sdk/client/streamableHttp.js";
import { z } from "zod";
const srv = Ibex.serve({
  port: Number(process.argv[2] || 0), hostname: "127.0.0.1",
  async fetch(req) {
    const m = new McpServer({ name: "s", version: "1.0.0" });
    m.registerTool("add", { inputSchema: { a: z.number(), b: z.number() } }, async ({ a, b }) => ({ content: [{ type: "text", text: String(a + b) }] }));
    const t = new WebStandardStreamableHTTPServerTransport({ sessionIdGenerator: undefined });
    await m.connect(t);
    return t.handleRequest(req);
  },
});
try {
  const c = new Client({ name: "c", version: "1.0.0" });
  await c.connect(new StreamableHTTPClientTransport(new URL(srv.url)));
  const res = await c.callTool({ name: "add", arguments: { a: 20, b: 22 } });
  await c.close();
  console.log(JSON.stringify({ ok: (res.content as any)[0]?.text === "42" }));
} finally { await srv.stop(true); }
`,
    "hono_and_cli.ts": `
import { Hono } from "hono";
import { streamSSE } from "hono/streaming";
import { Command } from "commander";
import pc from "picocolors";
import { createTwoFilesPatch } from "diff";
import { minimatch } from "minimatch";
const app = new Hono();
app.get("/sse", (c) => streamSSE(c, async (s) => { await s.writeSSE({ data: "ping" }); }));
const srv = Ibex.serve({ port: Number(process.argv[2] || 0), hostname: "127.0.0.1", fetch: app.fetch });
try {
  const txt = await (await fetch(srv.url + "sse")).text();
  const cmd = new Command().option("-n <v>").parse(["node", "x", "-n", "7"]);
  const patch = createTwoFilesPatch("a", "b", "1\\n", "2\\n");
  console.log(JSON.stringify({ ok: txt.includes("data: ping") && cmd.opts().n === "7" && pc.green("ok").includes("ok") && patch.includes("+2") && minimatch("src/a.ts", "src/**/*.ts") }));
} finally { await srv.stop(true); }
`,
    "vercel_ai.ts": `
import { generateText, streamText } from "ai";
import { createOpenAI } from "@ai-sdk/openai";
const srv = Ibex.serve({
  port: Number(process.argv[2] || 0), hostname: "127.0.0.1",
  async fetch(req) {
    const body = await req.json();
    if (body.stream) {
      const enc = new TextEncoder();
      const evs = [
        \`data: \${JSON.stringify({ id: "c1", object: "chat.completion.chunk", created: 1, model: body.model, choices: [{ index: 0, delta: { content: "ok-ai" }, finish_reason: null }] })}\\n\\n\`,
        \`data: \${JSON.stringify({ id: "c1", object: "chat.completion.chunk", created: 1, model: body.model, choices: [{ index: 0, delta: {}, finish_reason: "stop" }] })}\\n\\n\`,
        "data: [DONE]\\n\\n",
      ];
      let i = 0;
      return new Response(new ReadableStream({ pull(c) { if (i >= evs.length) { c.close(); return; } c.enqueue(enc.encode(evs[i++])); } }), { headers: { "content-type": "text/event-stream" } });
    }
    return Response.json({ id: "c0", object: "chat.completion", created: 1, model: body.model, choices: [{ index: 0, message: { role: "assistant", content: "sync-ai" }, finish_reason: "stop" }], usage: { prompt_tokens: 1, completion_tokens: 1, total_tokens: 2 } });
  },
});
try {
  const openai = createOpenAI({ apiKey: "sk-test", baseURL: srv.url + "v1" });
  const r = await generateText({ model: openai.chat("gpt-4o-mini"), prompt: "hi" });
  const s = streamText({ model: openai.chat("gpt-4o-mini"), prompt: "hi" });
  let out = "";
  for await (const d of s.textStream) out += d;
  console.log(JSON.stringify({ ok: r.text === "sync-ai" && out === "ok-ai" }));
} finally { await srv.stop(true); }
`,
  };

  const failures = [];
  async function check(label, run) {
    try {
      await run();
      console.log("PASS " + label);
    } catch (err) {
      failures.push(label);
      console.error("FAIL " + label, err.message);
    }
  }
  const modes = [["source"]];
  if (DO_BUILD) {
    modes.push(["stub", "--stub", STUB]);
    modes.push([FULL_AOT ? "aot-all" : "aot-leaves-only",
      FULL_AOT ? "--aot-all" : "--aot-leaves-only", "--aot-rt", AOT_RT]);
  }
  const flags = ["--allow-all", "--bundler", "native"];
  const runOpts = { encoding: "utf8", timeout: 25000, killSignal: "SIGKILL", cwd: tmp };
  for (const [name, src] of Object.entries(cases)) {
    const file = path.join(tmp, name);
    fs.writeFileSync(file, src);
    for (const [mode, ...args] of modes) {
      await check("[" + mode + "] " + name, () => {
        const bin = file + "." + mode;
        if (args.length) {
          execFileSync(IBEX, ["build", ...flags, ...args, file, "-o", bin], { stdio: "pipe" });
        }
        const out = args.length ? execFileSync(bin, [], runOpts)
          : execFileSync(IBEX, ["run", ...flags, file], runOpts);
        assert.equal(JSON.parse(out).ok, true, out);
      });
    }
    if (DO_BUILD) await check("[restricted package] " + name, async () => {
      const grants = [], argv = [];
      if (!["config.ts", "token.ts", "zod.ts"].includes(name)) {
        // Choose a peer before launch. A grant to listen never implies a grant to dial.
        const server = createServer();
        server.listen(0, "127.0.0.1");
        await once(server, "listening");
        const port = String(server.address().port);
        await new Promise(resolve => server.close(resolve));
        grants.push("--allow-listen=127.0.0.1:" + port, "--allow-connect=127.0.0.1:" + port);
        argv.push(port);
      }
      // @vercel/oidc includes the hostname in its user agent.
      if (name === "vercel_ai.ts") grants.push("--allow-os=hostname");
      const out = execFileSync(IBEX, ["run", ...grants, "--package", file + ".stub", ...argv], runOpts);
      assert.equal(JSON.parse(out).ok, true, out);
    });
  }
  await check("[restricted] Pi CLI read, edit, read back and deny sibling edit", () => replayPi(installer));
  if (failures.length) throw new Error("Failed checks include " + failures.join(", "));
  console.log("All live npm SDK compatibility checks passed.");
} finally {
  cleanup();
}
