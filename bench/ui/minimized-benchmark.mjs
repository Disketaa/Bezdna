// Windows-only, opt-in benchmark. The player must already be playing.
import { spawn, execFile } from "node:child_process";
import { promisify } from "node:util";
import { fileURLToPath } from "node:url";
import { dirname, join } from "node:path";

const exec = promisify(execFile);
const here = dirname(fileURLToPath(import.meta.url));

export async function runPhases({ window, playback, sleep, seconds }) {
  const initial = await window("inspect");
  if (initial.minimized) throw new Error("Player window must initially be visible");
  if (initial.playerCount !== undefined && initial.playerCount !== 1)
    throw new Error("Expected exactly one player process");
  const phases = [];
  let changed = false;
  try {
    for (const [name, action] of [
      ["visible", null],
      ["minimized", "minimize"],
      ["restored", "restore"],
    ]) {
      if (action) {
        changed = true;
        await window(action);
        if (action === "restore" && initial.maximized) await window("maximize");
      }
      await playback(name);
      const startedAt = new Date().toISOString();
      await sleep(seconds * 1000);
      const endedAt = new Date().toISOString();
      await playback(name);
      const state = await window("inspect");
      if (state.minimized !== (name === "minimized"))
        throw new Error("Window state changed during measurement");
      phases.push({ name, startedAt, endedAt });
    }
    return phases;
  } finally {
    if (changed) {
      await window("restore");
      if (initial.maximized) await window("maximize");
    }
  }
}

export function summarize(rows, phase) {
  const from = Date.parse(phase.startedAt),
    to = Date.parse(phase.endedAt);
  let covered = 0,
    total = 0,
    backend = 0,
    webview = 0,
    samples = 0;
  for (const row of rows) {
    if (row.type !== "sample") continue;
    const end = Date.parse(row.timestamp_utc),
      start = end - row.interval_seconds * 1000;
    const overlap = Math.max(0, Math.min(to, end) - Math.max(from, start)) / 1000;
    if (!overlap) continue;
    if (!row.root_present) throw new Error("Player process disappeared during sampling");
    covered += overlap;
    samples++;
    total += row.cpu_percent * overlap;
    for (const process of row.processes) {
      if (process.name === "bezdna.exe") backend += process.cpu_percent * overlap;
      else if (process.name === "msedgewebview2.exe") webview += process.cpu_percent * overlap;
    }
  }
  if (covered < ((to - from) / 1000) * 0.9) throw new Error("Insufficient CPU sample coverage");
  return {
    ...phase,
    coveredSeconds: covered,
    samples,
    totalPercent: total / covered,
    backendPercent: backend / covered,
    webviewPercent: webview / covered,
  };
}

async function main() {
  const pid = Number(process.argv[2]);
  const seconds = process.argv[3] === undefined ? 10 : Number(process.argv[3]);
  if (process.platform !== "win32") throw new Error("Windows is required");
  if (
    !Number.isInteger(pid) ||
    pid < 1 ||
    !Number.isInteger(seconds) ||
    seconds < 3 ||
    seconds > 300
  )
    throw new Error("Usage: node bench/ui/minimized-benchmark.mjs PID [seconds per phase: 3-300]");
  if (typeof WebSocket !== "function" || typeof fetch !== "function")
    throw new Error("Node.js with global fetch and WebSocket is required");
  const controller = new AbortController();
  const interrupt = () => controller.abort();
  process.once("SIGINT", interrupt);
  process.once("SIGTERM", interrupt);
  const sleep = (ms) =>
    new Promise((resolve, reject) => {
      if (controller.signal.aborted) return reject(new Error("Interrupted"));
      const timer = setTimeout(() => {
        controller.signal.removeEventListener("abort", abort);
        resolve();
      }, ms);
      function abort() {
        clearTimeout(timer);
        reject(new Error("Interrupted"));
      }
      controller.signal.addEventListener("abort", abort, { once: true });
    });
  const window = async (action) =>
    JSON.parse(
      (
        await exec(
          "powershell.exe",
          [
            "-NoProfile",
            "-NonInteractive",
            "-File",
            join(here, "window-state.ps1"),
            "-ProcessId",
            String(pid),
            "-Action",
            action,
          ],
          { timeout: 15000 },
        )
      ).stdout,
    );
  let initial;
  try {
    initial = await window("inspect");
  } catch {
    throw new Error("Player process or visible window unavailable");
  }
  if (initial.playerCount !== 1) throw new Error("Expected exactly one player process");
  if (initial.minimized) throw new Error("Player window must initially be visible");
  let response;
  try {
    response = await fetch("http://127.0.0.1:9222/json/list", {
      signal: AbortSignal.timeout(5000),
    });
  } catch {
    throw new Error("CDP discovery failed; launch the player with the benchmark launcher");
  }
  if (!response.ok) throw new Error("CDP discovery failed");
  const targets = await response.json();
  const sockets = [];
  let sampler;
  try {
    const candidates = [];
    for (const target of targets) {
      if (target.type !== "page") continue;
      let url;
      try {
        url = new URL(target.webSocketDebuggerUrl);
      } catch {
        continue;
      }
      if (
        url.protocol !== "ws:" ||
        !["localhost", "127.0.0.1", "[::1]"].includes(url.hostname) ||
        url.port !== "9222"
      )
        continue;
      const ws = new WebSocket(url);
      sockets.push(ws);
      try {
        await new Promise((resolve, reject) => {
          const timer = setTimeout(() => reject(new Error("CDP connection timed out")), 5000);
          ws.addEventListener(
            "open",
            () => {
              clearTimeout(timer);
              resolve();
            },
            { once: true },
          );
          ws.addEventListener(
            "error",
            () => {
              clearTimeout(timer);
              reject(new Error("CDP connection failed"));
            },
            { once: true },
          );
        });
        let id = 0;
        const evaluate = (expression) =>
          new Promise((resolve, reject) => {
            const request = ++id;
            const timer = setTimeout(() => {
              ws.removeEventListener("message", onMessage);
              reject(new Error("CDP command timed out"));
            }, 5000);
            function onMessage(event) {
              const msg = JSON.parse(event.data);
              if (msg.id !== request) return;
              clearTimeout(timer);
              ws.removeEventListener("message", onMessage);
              if (msg.error || msg.result?.exceptionDetails)
                reject(new Error("CDP evaluation failed"));
              else resolve(msg.result?.result?.value);
            }
            ws.addEventListener("message", onMessage);
            ws.send(
              JSON.stringify({
                id: request,
                method: "Runtime.evaluate",
                params: { expression, returnByValue: true },
              }),
            );
          });
        if (
          await evaluate(
            "Boolean(window.__TAURI__ && document.querySelector('track-progress') && document.querySelector('gradient-canvas'))",
          )
        )
          candidates.push(evaluate);
      } catch {
        ws.close();
      }
    }
    if (candidates.length !== 1) throw new Error("Expected exactly one matching Tauri WebView");
    const evaluate = candidates[0];
    const playback = async () => {
      if (!(await evaluate("document.body?.dataset.playing === 'true'")))
        throw new Error("Playback is not active");
    };
    await playback();
    sampler = spawn(
      "powershell.exe",
      [
        "-NoProfile",
        "-NonInteractive",
        "-File",
        join(here, "../cpu/cpu-sample.ps1"),
        "-ProcessId",
        String(pid),
        "-DurationSeconds",
        String(seconds * 3 + 25),
      ],
      { windowsHide: true },
    );
    let output = "",
      errors = "";
    sampler.stdout.setEncoding("utf8");
    sampler.stdout.on("data", (data) => {
      output += data;
    });
    sampler.stderr.setEncoding("utf8");
    sampler.stderr.on("data", (data) => {
      errors += data;
    });
    const finished = new Promise((resolve, reject) => {
      sampler.on("error", reject);
      sampler.on("close", (code) =>
        code === 0 ? resolve() : reject(new Error("CPU sampler failed")),
      );
    });
    // Attach a handler immediately, even if sampling fails before the phases finish.
    finished.catch(() => {});
    await sleep(3000);
    const phases = await runPhases({ window, playback, sleep, seconds });
    await finished;
    const rows = output.split(/\r?\n/).filter(Boolean).map(JSON.parse);
    if (!rows.some((row) => row.type === "summary" && row.root_pid === pid))
      throw new Error("CPU sampler did not complete");
    console.log(
      JSON.stringify({
        status: "success",
        pid,
        phases: phases.map((phase) => summarize(rows, phase)),
      }),
    );
  } finally {
    if (sampler && sampler.exitCode === null) sampler.kill();
    for (const ws of sockets) ws.close();
    process.removeListener("SIGINT", interrupt);
    process.removeListener("SIGTERM", interrupt);
  }
}

if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1]) {
  main().catch((error) => {
    console.error(`Benchmark failed: ${error.message}`);
    process.exitCode = 1;
  });
}
