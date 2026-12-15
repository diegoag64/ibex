"use strict";

// CPU work in a request logging worker: parse a batch of JSON lines, group
// routes with dynamic path segments and emit the aggregates for ingestion.
const requests = [];
const resources = ["orders", "products", "invoices", "users"];
for (let i = 0; i < 2048; i++) {
  const path = i % 9 === 0 ? "/health" : "/api/" + resources[i % 4] + "/" + (1000 + i);
  requests.push(JSON.stringify({
    method: i % 5 ? "GET" : "POST",
    path: path + (i % 7 ? "" : "?trace=" + i),
    status: i % 19 === 0 ? 503 : i % 13 === 0 ? 404 : 200,
    ms: 1 + (i * 17) % 110,
  }));
}
const batch = requests.join("\n");

function benchMain() {
  const groups = new Map();
  for (const line of batch.split("\n")) {
    const request = JSON.parse(line);
    const path = request.path.replace(/\?.*$/, "").replace(/\/\d+$/, "/:id");
    const key = request.method + " " + path;
    let group = groups.get(key);
    if (group === undefined) {
      group = {key, count: 0, errors: 0, ms: 0};
      groups.set(key, group);
    }
    group.count++;
    group.errors += request.status >= 400 ? 1 : 0;
    group.ms += request.ms;
  }
  const report = JSON.stringify(Array.from(groups.values()));
  let digest = 0;
  for (let i = 0; i < report.length; i++) digest = (Math.imul(digest, 31) + report.charCodeAt(i)) | 0;
  return digest;
}
