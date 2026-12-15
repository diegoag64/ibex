# Next.js dev server needs executable eval

**Status:** Closed
**Resolution:** Trusted file evaluation loads the edge ponyfill. Next serves the page with HTTP 200 and reports the Ibex executable in server-side props.
**Systems:** Standalone, Modules, Runtime
**Author:** Codex
**Date:** 2026-12-14

Use a Pages Router app with Next.js 15.5.29, React 19.3.1 and React DOM
19.3.1 on macOS arm64. A single page returning a `<main>` element and
a `getServerSideProps` function is enough.

```sh
NEXT_TELEMETRY_DISABLED=1 ibex node_modules/next/dist/bin/next dev --hostname 127.0.0.1 --port 3000
```

Node v26.7.0 serves the page. Ibex exits before listening with
`TypeError: eval() is disabled in capability-lockdown mode`. Loading
the telemetry storage module imports the edge runtime ponyfill even
when telemetry collection is disabled.

To isolate the failure, run this file with each runtime in the same
project. Node prints `function`. Ibex throws while loading the dependency.

```js
const { fetch } = require("next/dist/compiled/@edge-runtime/ponyfill");
console.log(typeof fetch);
```

In `next/dist/compiled/@edge-runtime/primitives/load.js`,
`requireWithFakeGlobalScope` builds a function expression around bundled
module text. It evaluates the expression and immediately calls the result
with a custom global object, module, exports and local bindings.

The [scope trade](../../rules/NOT-DOING.md) allows executable `eval`
in trusted source files and retires two special cases. Keep the embedded
VM and closed stubs free of runtime compilation. See the
[loader design](../../llp/0019.003-node-compatibility.rfc.md#6-source-loader)
and the [application checks](../../llp/0019.003-node-compatibility.rfc.md#7-evidence-and-next-decisions)
for the follow-up fixes and server results.
