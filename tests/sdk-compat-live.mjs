#!/usr/bin/env node
// Opt-in live npm SDK compatibility smoke runner for `ibex-standalone`.
//
// Installs real unmodified npm packages into a disposable temp directory and verifies
// every SDK end-to-end against `Ibex.serve` under `ibex run --allow-all --bundler native` (plus
// optional `--build` for standalone stub and `--aot-leaves-only` verification).
//
// Usage:
//   node tests/sdk-compat-live.mjs
//   node tests/sdk-compat-live.mjs --build

import { execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";

const REPO = path.resolve(import.meta.dirname, "..");
const IBEX = process.env.IBEX_BIN || path.join(REPO, "target/release/ibex");
const DO_BUILD = process.argv.includes("--build");
const STUB = process.env.IBEX_STUB || path.join(REPO, "target/release/ibex-stub");
const AOT_RT = process.env.IBEX_AOT_RT || path.join(REPO, "target/release/libibex_standalone_aot_rt.a");

if (!fs.existsSync(IBEX)) {
  console.error(`missing ibex binary at ${IBEX}; build with: cargo build --release --bin ibex --features net,sqlite`);
  process.exit(2);
}

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "ibex-live-sdk-"));
const cleanup = () => fs.rmSync(tmp, { recursive: true, force: true });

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
          "diff": "9.0.0",
          "minimatch": "11.0.12",
        },
      },
      null,
      2,
    ),
  );

  const installer = process.env.SDK_INSTALLER || "bun";
  execFileSync(installer, ["install"], { cwd: tmp, stdio: "inherit" });

  const cases = {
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
  port: 0, hostname: "127.0.0.1",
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
  port: 0, hostname: "127.0.0.1",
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
  port: 0, hostname: "127.0.0.1",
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
const srv = Ibex.serve({ port: 0, hostname: "127.0.0.1", fetch: app.fetch });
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
  port: 0, hostname: "127.0.0.1",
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

  for (const [name, src] of Object.entries(cases)) {
    const file = path.join(tmp, name);
    fs.writeFileSync(file, src);
    const out = execFileSync(IBEX, ["run", "--allow-all", "--bundler", "native", file], { encoding: "utf8", timeout: 25000 }).trim();
    const parsed = JSON.parse(out);
    if (!parsed.ok) throw new Error(`${name} failed: ${out}`);
    console.log(`PASS [run native]  ${name}: ${out}`);

    if (DO_BUILD && fs.existsSync(STUB)) {
      const bin = path.join(tmp, name.replace(".ts", "_stub"));
      execFileSync(IBEX, ["build", "--allow-all", "--bundler", "native", "--stub", STUB, file, "-o", bin], { stdio: "pipe" });
      const bout = execFileSync(bin, [], { encoding: "utf8", timeout: 25000 }).trim();
      if (!JSON.parse(bout).ok) throw new Error(`${name} stub failed: ${bout}`);
      console.log(`PASS [build stub]  ${name}: ${bout}`);
    }
    if (DO_BUILD && fs.existsSync(AOT_RT)) {
      const bin = path.join(tmp, name.replace(".ts", "_aot"));
      execFileSync(IBEX, ["build", "--allow-all", "--bundler", "native", "--aot-leaves-only", "--aot-rt", AOT_RT, file, "-o", bin], { stdio: "pipe" });
      const aout = execFileSync(bin, [], { encoding: "utf8", timeout: 25000 }).trim();
      if (!JSON.parse(aout).ok) throw new Error(`${name} aot failed: ${aout}`);
      console.log(`PASS [build aot]   ${name}: ${aout}`);
    }
  }
  console.log("All live npm SDK compatibility checks passed.");
} finally {
  cleanup();
}
