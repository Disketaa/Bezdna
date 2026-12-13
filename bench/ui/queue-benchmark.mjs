import { spawn } from "node:child_process";
import { mkdtemp, readFile, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { createServer } from "vite";

const browser = process.argv[2];
if (!browser) throw new Error("Pass the path to a Chromium browser executable");
const runs = Math.max(1, Number(process.argv[3] ?? 3));
const profile = await mkdtemp(join(tmpdir(), "bezdna-queue-"));
const vite = await createServer({
  server: { host: "127.0.0.1", port: 0 },
  plugins: [
    {
      name: "queue-benchmark-page",
      configureServer(server) {
        server.middlewares.use("/__queue-benchmark", (_request, response) => {
          response.setHeader("Content-Type", "text/html");
          response.end('<!doctype html><meta charset="utf-8"><div id="dock"></div>');
        });
      },
    },
  ],
});

let processHandle;
let socket;
try {
  await vite.listen();
  const { port } = vite.httpServer.address();
  processHandle = spawn(
    browser,
    [
      "--headless=new",
      "--remote-debugging-port=0",
      "--no-first-run",
      `--user-data-dir=${profile}`,
      `http://127.0.0.1:${port}/__queue-benchmark`,
    ],
    { windowsHide: true, stdio: "ignore" },
  );
  const address = join(profile, "DevToolsActivePort");
  let cdpPort;
  for (let attempt = 0; attempt < 100 && !cdpPort; attempt++) {
    cdpPort = (await readFile(address, "utf8").catch(() => "")).split("\n")[0];
    if (!cdpPort) await delay(100);
  }
  if (!cdpPort) throw new Error("Chromium did not expose a debug port");
  const tabs = await (await fetch(`http://127.0.0.1:${cdpPort}/json/list`)).json();
  const page = tabs.find(({ url }) => url.endsWith("/__queue-benchmark"));
  if (!page) throw new Error("Benchmark page not found");
  socket = new WebSocket(page.webSocketDebuggerUrl);
  await new Promise((resolve, reject) => {
    socket.addEventListener("open", resolve, { once: true });
    socket.addEventListener("error", reject, { once: true });
  });

  let id = 0;
  const browserErrors = [];
  socket.addEventListener("message", ({ data }) => {
    const msg = JSON.parse(data);
    if (msg.method === "Runtime.exceptionThrown") {
      browserErrors.push(
        msg.params?.exceptionDetails?.exception?.description ??
          msg.params?.exceptionDetails?.text ??
          "Unknown browser exception",
      );
    }
  });

  const cdp = (method, params) =>
    new Promise((resolve, reject) => {
      const requestId = ++id;
      const listener = ({ data }) => {
        const reply = JSON.parse(data);
        if (reply.id !== requestId) return;
        clearTimeout(timeout);
        socket.removeEventListener("message", listener);
        if (reply.error) reject(new Error(reply.error.message));
        else resolve(reply.result);
      };
      const timeout = setTimeout(() => {
        socket.removeEventListener("message", listener);
        reject(new Error(`${method} timed out`));
      }, 15000);
      socket.addEventListener("message", listener);
      socket.send(JSON.stringify({ id: requestId, method, params }));
    });

  await cdp("Performance.enable");
  await cdp("Runtime.enable");

  const metrics = async () =>
    Object.fromEntries(
      (await cdp("Performance.getMetrics")).metrics.map(({ name, value }) => [name, value]),
    );

  const deltaProfile = (before, after) => ({
    layoutMs: (after.LayoutDuration - before.LayoutDuration) * 1000,
    styleMs: (after.RecalcStyleDuration - before.RecalcStyleDuration) * 1000,
    scriptMs: (after.ScriptDuration - before.ScriptDuration) * 1000,
    taskMs: (after.TaskDuration - before.TaskDuration) * 1000,
    jsHeapDeltaBytes: after.JSHeapUsedSize - before.JSHeapUsedSize,
  });

  const evalPage = async (fn, ...args) => {
    const serialized = args.map((arg) => JSON.stringify(arg)).join(", ");
    const { result, exceptionDetails } = await cdp("Runtime.evaluate", {
      expression: `(${fn})(${serialized})`,
      awaitPromise: true,
      returnByValue: true,
    });
    if (exceptionDetails)
      throw new Error(exceptionDetails.exception?.description ?? exceptionDetails.text);
    return result.value;
  };

  const median = (values) => {
    const sorted = [...values].sort((a, b) => a - b);
    return sorted[Math.floor(sorted.length / 2)];
  };

  const summary = [];
  for (const size of [10, 100, 999]) {
    const runResults = [];
    for (let run = 0; run < runs; run++) {
      browserErrors.length = 0;
      await cdp("HeapProfiler.collectGarbage");
      await evalPage(setupBench, size);

      const scrollBefore = await metrics();
      const scrollStats = await evalPage(runScrollPhase, size);
      const scrollAfter = await metrics();
      if (scrollStats.peakCards > 13)
        throw new Error(`Queue virtualization failed for ${size} tracks`);

      let dragStats;
      let mutationStats;
      if (size === 999) {
        const target = await evalPage(getDragStartPoint);
        const dragBefore = await metrics();
        await evalPage(startFrameProbe);
        await cdp("Input.dispatchMouseEvent", {
          type: "mousePressed",
          button: "left",
          buttons: 1,
          clickCount: 1,
          x: target.x,
          y: target.y,
        });
        let dragStarted = false;
        for (let step = 1; step <= 16; step++) {
          await cdp("Input.dispatchMouseEvent", {
            type: "mouseMoved",
            button: "left",
            buttons: 1,
            x: target.x + step * 14,
            y: target.y,
          });
          const state = await evalPage(sampleDragFrame);
          dragStarted ||= state.cardDragging;
        }
        await cdp("Input.dispatchMouseEvent", {
          type: "mouseReleased",
          button: "left",
          buttons: 0,
          clickCount: 1,
          x: target.x + 16 * 14,
          y: target.y,
        });
        const dropState = await evalPage(finishDragProbe);
        const dragAfter = await metrics();
        if (!dragStarted) throw new Error("CDP drag did not enter card-dragging state");
        if (!dropState.reordered) throw new Error("CDP drag did not reorder queue entries");
        if (dropState.stillDragging) throw new Error("Drag state remained active after mouseup");
        dragStats = { p95FrameMs: dropState.p95FrameMs, ...deltaProfile(dragBefore, dragAfter) };

        const removeBefore = await metrics();
        const removeMs = await evalPage(runRemovePhase);
        const removeAfter = await metrics();
        const shuffleBefore = await metrics();
        const shuffleMs = await evalPage(runShufflePhase);
        const shuffleAfter = await metrics();
        mutationStats = {
          removeMs,
          removeProfile: deltaProfile(removeBefore, removeAfter),
          shuffleMs,
          shuffleProfile: deltaProfile(shuffleBefore, shuffleAfter),
        };
      }

      const cardsAfterClear = await evalPage(cleanupBench);
      if (cardsAfterClear !== 0)
        throw new Error(`Queue cards remained after clear for ${size} tracks: ${cardsAfterClear}`);
      if (browserErrors.length > 0)
        throw new Error(`Browser errors during ${size}-track run: ${browserErrors.join("; ")}`);

      runResults.push({
        scroll: { ...scrollStats, ...deltaProfile(scrollBefore, scrollAfter) },
        ...(dragStats ? { drag: dragStats } : {}),
        ...(mutationStats ? { mutations: mutationStats } : {}),
      });
    }

    const row = {
      size,
      runs,
      peakCards: Math.max(...runResults.map((r) => r.scroll.peakCards)),
      peakElements: Math.max(...runResults.map((r) => r.scroll.peakElements)),
      scrollP95FrameMs: median(runResults.map((r) => r.scroll.p95FrameMs)),
      scrollLayoutMs: median(runResults.map((r) => r.scroll.layoutMs)),
      scrollScriptMs: median(runResults.map((r) => r.scroll.scriptMs)),
      scrollTaskMs: median(runResults.map((r) => r.scroll.taskMs)),
      jsHeapDeltaBytes: median(runResults.map((r) => r.scroll.jsHeapDeltaBytes)),
    };
    if (size === 999) {
      row.dragP95FrameMs = median(runResults.map((r) => r.drag.p95FrameMs));
      row.dragLayoutMs = median(runResults.map((r) => r.drag.layoutMs));
      row.dragScriptMs = median(runResults.map((r) => r.drag.scriptMs));
      row.dragTaskMs = median(runResults.map((r) => r.drag.taskMs));
      row.removeMs = median(runResults.map((r) => r.mutations.removeMs));
      row.shuffleMs = median(runResults.map((r) => r.mutations.shuffleMs));
    }
    summary.push(row);
  }

  console.log(JSON.stringify(summary, null, 2));
} finally {
  socket?.close();
  if (processHandle?.pid && processHandle.exitCode === null) {
    const exited = new Promise((resolve) => processHandle.once("exit", resolve));
    processHandle.kill();
    await exited;
  }
  await vite.close();
  await rm(profile, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 });
}

async function setupBench(size) {
  const { mountDockPlayback } = await import("/src/dev/dock.ts");
  const { ImageResources } = await import("/src/modules/image-resources.ts");
  await import("/src/styles/base.css");
  const dock = document.querySelector("#dock");
  const canvas = document.createElement("canvas");
  canvas.width = canvas.height = 96;
  canvas.getContext("2d").fillRect(0, 0, 96, 96);
  const bytes = await (await new Promise((resolve) => canvas.toBlob(resolve))).arrayBuffer();
  let imageRequests = 0;
  const requestedSources = new Set();
  const images = new ImageResources(async (source) => {
    imageRequests++;
    requestedSources.add(source);
    return bytes;
  });
  let entries = Array.from({ length: size }, (_, i) => ({
    id: String(i),
    track: { title: `Track ${i}`, artist: "Artist", thumbnail_url: `cover-${i}` },
  }));
  let reordered = false;
  const noop = () => {};
  let controls;
  controls = mountDockPlayback(
    dock,
    noop,
    noop,
    noop,
    noop,
    noop,
    noop,
    noop,
    async (fromId, toId) => {
      const fromIndex = entries.findIndex((entry) => entry.id === fromId);
      const toIndex = entries.findIndex((entry) => entry.id === toId);
      if (fromIndex < 0 || toIndex < 0 || fromIndex === toIndex) return;
      const [moved] = entries.splice(fromIndex, 1);
      entries.splice(toIndex, 0, moved);
      reordered = true;
      controls.updateQueue(entries, 0);
    },
    noop,
    noop,
    noop,
    images,
    noop,
    noop,
    noop,
  );
  const strip = dock.querySelector("bezdna-queue-strip");
  strip.style.width = "648px";
  controls.updateQueue(entries, 0);
  globalThis.__queueBench = {
    dock,
    controls,
    strip,
    images,
    getEntries: () => entries,
    setEntries: (next) => {
      entries = next;
    },
    wasReordered: () => reordered,
    getImageStats: () => ({
      imageRequests,
      repeatImageRequests: imageRequests - requestedSources.size,
    }),
  };
}

async function runScrollPhase(size) {
  const { strip, getImageStats } = globalThis.__queueBench;
  const intervals = [];
  let previous;
  let peakCards = 0;
  let peakElements = 0;
  for (let index = 0; index < 72; index++) {
    const now = await new Promise(requestAnimationFrame);
    if (previous !== undefined) intervals.push(now - previous);
    previous = now;
    peakCards = Math.max(peakCards, strip.querySelectorAll(".queue-strip-card").length);
    peakElements = Math.max(peakElements, strip.querySelectorAll("*").length);
    if (index % 12 === 0) strip.scrollToTrack(index % 24 ? 0 : size - 1);
  }
  intervals.sort((a, b) => a - b);
  return {
    peakCards,
    peakElements,
    p95FrameMs: intervals[Math.floor(intervals.length * 0.95)],
    ...getImageStats(),
  };
}

function getDragStartPoint() {
  const { strip } = globalThis.__queueBench;
  const card = strip.querySelector(".queue-strip-card");
  const rect = card.getBoundingClientRect();
  return { x: rect.left + rect.width / 2, y: rect.top + rect.height / 2 };
}

function startFrameProbe() {
  globalThis.__dragProbe = { intervals: [], previous: undefined };
}

async function sampleDragFrame() {
  const { strip } = globalThis.__queueBench;
  const probe = globalThis.__dragProbe;
  const now = await new Promise(requestAnimationFrame);
  if (probe.previous !== undefined) probe.intervals.push(now - probe.previous);
  probe.previous = now;
  return { cardDragging: strip.hasAttribute("data-card-dragging") };
}

async function finishDragProbe() {
  const { strip, wasReordered } = globalThis.__queueBench;
  await new Promise(requestAnimationFrame);
  const intervals = [...globalThis.__dragProbe.intervals].sort((a, b) => a - b);
  return {
    reordered: wasReordered(),
    stillDragging: strip.hasAttribute("data-dragging"),
    p95FrameMs: intervals[Math.floor(intervals.length * 0.95)] ?? 0,
  };
}

async function runRemovePhase() {
  const { controls, getEntries, setEntries } = globalThis.__queueBench;
  const next = getEntries().slice(1);
  setEntries(next);
  const start = performance.now();
  controls.updateQueue(next, 0);
  await new Promise(requestAnimationFrame);
  return performance.now() - start;
}

async function runShufflePhase() {
  const { controls, getEntries, setEntries } = globalThis.__queueBench;
  const next = getEntries().slice().reverse();
  setEntries(next);
  const start = performance.now();
  controls.updateQueue(next, 0, true);
  await new Promise(requestAnimationFrame);
  return performance.now() - start;
}

async function cleanupBench() {
  const { dock, controls, strip, images } = globalThis.__queueBench;
  controls.updateQueue([], -1);
  await Promise.all(
    strip.getAnimations({ subtree: true }).map((animation) => animation.finished.catch(() => {})),
  );
  await Promise.resolve();
  const cardsAfterClear = strip.querySelectorAll(".queue-strip-card").length;
  controls.dispose();
  images.dispose();
  dock.replaceChildren();
  delete globalThis.__queueBench;
  delete globalThis.__dragProbe;
  return cardsAfterClear;
}
