#!/usr/bin/env node
// Reference Lian L2 stdio JSON-RPC 2.0 Plugin
import readline from "node:readline";

let tickCount = 0;
let pingCount = 0;

function emitTask(note = "Ready") {
  const now = Date.now();
  const frame = {
    jsonrpc: "2.0",
    method: "task.upsert",
    params: {
      id: "plugin:demo-rpc",
      node_id: "",
      source_id: "plugin.demo-rpc",
      parent_id: null,
      kind: "plugin.rpc",
      title: "Demo RPC Worker",
      status: "running",
      severity: "info",
      progress: null,
      tags: ["plugin", "demo"],
      badge: `pings:${pingCount}`,
      summary: `${note} · ticks=${tickCount} · pings=${pingCount}`,
      metrics: [
        { label: "Ticks", value: String(tickCount), unit: null, tone: "ok" },
        { label: "Pings", value: String(pingCount), unit: null, tone: "neutral" },
      ],
      payload: { tickCount, pingCount, note },
      raw: null,
      actions: [
        { id: "ping", label: "Ping", kind: "plugin_rpc", danger: false },
        { id: "reset", label: "Reset", kind: "plugin_rpc", danger: false },
      ],
      started_at: now,
      updated_at: now,
      ttl_ms: null,
    },
  };
  process.stdout.write(JSON.stringify(frame) + "\n");
}

const rl = readline.createInterface({ input: process.stdin, crlfDelay: Infinity });
rl.on("line", (line) => {
  if (!line.trim()) return;
  try {
    const msg = JSON.parse(line);
    if (msg.method === "lian.init") {
      tickCount = 1;
      emitTask("Initialized via lian.init");
    } else if (msg.method === "lian.refresh") {
      tickCount += 1;
      emitTask("Refreshed via lian.refresh");
    } else if (msg.method === "lian.action") {
      const actionId = msg.params?.action_id;
      if (actionId === "ping") {
        pingCount += 1;
        emitTask(`Handled lian.action(${actionId})`);
      } else if (actionId === "reset") {
        pingCount = 0;
        emitTask("Counters reset");
      } else {
        emitTask(`Unknown action ${actionId}`);
      }
    }
  } catch {
    // Ignore malformed lines
  }
});
