import { spawn } from "node:child_process";
import { mkdtemp, readFile, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { createServer } from "vite";

const browser = process.argv[2];
if (!browser) throw new Error("Pass the path to a Chromium browser executable");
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
  const metrics = async () =>
    Object.fromEntries(
      (await cdp("Performance.getMetrics")).metrics.map(({ name, value }) => [name, value]),
    );
  const rows = [];
  for (const size of [10, 100, 999]) {
    await cdp("HeapProfiler.collectGarbage");
    const before = await metrics();
    const { result, exceptionDetails } = await cdp("Runtime.evaluate", {
      expression: `(${scenario})(${size})`,
      awaitPromise: true,
      returnByValue: true,
    });
    if (exceptionDetails)
      throw new Error(exceptionDetails.exception?.description ?? exceptionDetails.text);
    const after = await metrics();
    if (result.value.peakCards > 13 || result.value.cardsAfterClear !== 0) {
      console.error("Failed metrics:", size, result.value);
      throw new Error(`Queue virtualization failed for ${size} tracks`);
    }
    rows.push({
      size,
      ...result.value,
      rendererTaskMs: (after.TaskDuration - before.TaskDuration) * 1000,
      jsHeapDeltaBytes: after.JSHeapUsedSize - before.JSHeapUsedSize,
    });
  }
  console.log(JSON.stringify(rows, null, 2));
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

async function scenario(size) {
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
  const noop = () => {};
  const controls = mountDockPlayback(
    dock,
    noop,
    noop,
    noop,
    noop,
    noop,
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
  const entries = Array.from({ length: size }, (_, i) => ({
    id: String(i),
    track: { title: `Track ${i}`, artist: "Artist", thumbnail_url: `cover-${i}` },
  }));
  controls.updateQueue(entries, 0);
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
  let mutations;
  if (size === 999) {
    const firstCard = strip.querySelector(".queue-strip-card");
    const rect = firstCard.getBoundingClientRect();
    const startX = rect.left + rect.width / 2;
    const startY = rect.top + rect.height / 2;
    const dragIntervals = [];
    firstCard.dispatchEvent(
      new PointerEvent("pointerdown", {
        bubbles: true,
        pointerId: 1,
        pointerType: "mouse",
        button: 0,
        clientX: startX,
        clientY: startY,
      }),
    );
    let dragPrev;
    for (let step = 1; step <= 16; step++) {
      window.dispatchEvent(
        new PointerEvent("pointermove", {
          pointerId: 1,
          clientX: startX + step * 12,
          clientY: startY,
        }),
      );
      const now = await new Promise(requestAnimationFrame);
      if (dragPrev !== undefined) dragIntervals.push(now - dragPrev);
      dragPrev = now;
    }
    window.dispatchEvent(
      new PointerEvent("pointerup", {
        pointerId: 1,
        button: 0,
        clientX: startX + 192,
        clientY: startY,
      }),
    );
    strip.finishDrop();
    dragIntervals.sort((a, b) => a - b);
    const removeStart = performance.now();
    controls.updateQueue(entries.slice(1), 0);
    await new Promise(requestAnimationFrame);
    const removeMs = performance.now() - removeStart;
    const shuffleStart = performance.now();
    controls.updateQueue(entries.slice(1).reverse(), 0, true);
    await new Promise(requestAnimationFrame);
    const shuffleMs = performance.now() - shuffleStart;
    mutations = {
      dragP95FrameMs: dragIntervals[Math.floor(dragIntervals.length * 0.95)] ?? 0,
      removeMs,
      shuffleMs,
    };
  }
  controls.updateQueue([], -1);
  await Promise.all(
    strip.getAnimations({ subtree: true }).map((animation) => animation.finished.catch(() => {})),
  );
  await Promise.resolve();
  const cardsAfterClear = strip.querySelectorAll(".queue-strip-card").length;
  controls.dispose();
  images.dispose();
  dock.replaceChildren();
  return {
    peakCards,
    peakElements,
    p95FrameMs: intervals[Math.floor(intervals.length * 0.95)],
    imageRequests,
    repeatImageRequests: imageRequests - requestedSources.size,
    cardsAfterClear,
    ...(mutations ? { mutations } : {}),
  };
}
