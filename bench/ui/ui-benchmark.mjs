/* Runs live playback scenarios that change playback and search history.
See bench/README.md for setup and side effects. */

const report = { timestamp: new Date().toISOString(), status: "error", periods: [], errors: [] };
const sockets = new Set();

function connect(address) {
  return new Promise((resolve, reject) => {
    let url;
    try {
      url = new URL(address);
    } catch {
      reject(new Error("Invalid CDP endpoint"));
      return;
    }
    if (
      url.protocol !== "ws:" ||
      !["localhost", "127.0.0.1", "[::1]"].includes(url.hostname) ||
      url.port !== "9222"
    ) {
      reject(new Error("CDP endpoint is not local"));
      return;
    }
    const ws = new WebSocket(url);
    sockets.add(ws);
    const timer = setTimeout(() => {
      ws.close();
      reject(new Error("CDP connection timed out"));
    }, 5000);
    ws.addEventListener(
      "open",
      () => {
        clearTimeout(timer);
        resolve(ws);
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
}

function client(ws) {
  let id = 0;
  const pending = new Map();
  ws.addEventListener("message", (event) => {
    let message;
    try {
      message = JSON.parse(event.data);
    } catch {
      return;
    }
    const request = pending.get(message.id);
    if (!request) return;
    pending.delete(message.id);
    clearTimeout(request.timer);
    if (message.error) request.reject(new Error("CDP command failed"));
    else request.resolve(message.result);
  });
  ws.addEventListener("close", () => {
    for (const request of pending.values()) {
      clearTimeout(request.timer);
      request.reject(new Error("CDP connection closed"));
    }
    pending.clear();
  });
  return (method, params = {}, timeout = 5000) =>
    new Promise((resolve, reject) => {
      const requestId = ++id;
      const timer = setTimeout(() => {
        pending.delete(requestId);
        reject(new Error("CDP command timed out"));
      }, timeout);
      pending.set(requestId, { resolve, reject, timer });
      try {
        ws.send(JSON.stringify({ id: requestId, method, params }));
      } catch {
        clearTimeout(timer);
        pending.delete(requestId);
        reject(new Error("CDP send failed"));
      }
    });
}

async function evaluate(send, expression, timeout = 5000) {
  const result = await send(
    "Runtime.evaluate",
    { expression, returnByValue: true, awaitPromise: true },
    timeout,
  );
  if (result.exceptionDetails || result.result?.subtype === "error")
    throw new Error("Page evaluation failed");
  return result.result?.value;
}

// Runs in the verified WebView. Never include page-provided errors or URLs in the report.
async function benchmark() {
  const result = {
    viewport: { width: innerWidth, height: innerHeight, devicePixelRatio },
    periods: [],
    errors: [],
  };
  const now = () => new Date().toISOString();
  const wait = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
  const until = async (predicate, ms, error) => {
    const end = performance.now() + ms;
    while (performance.now() < end) {
      if (predicate()) return;
      await wait(100);
    }
    throw new Error(error);
  };
  const progress = () => {
    const value = document.querySelector("track-progress")?.getAttribute("position");
    return value == null || value === "" ? NaN : Number(value);
  };
  const playing = () => document.body?.dataset.playing === "true";
  const duration = () => {
    const value = document.querySelector("track-progress")?.getAttribute("duration");
    return value == null || value === "" ? NaN : Number(value);
  };
  const nowPlayingKey = () => {
    const current = document.querySelector("now-playing");
    return `${current?.getAttribute("title") ?? ""}\u0000${current?.getAttribute("artist") ?? ""}`;
  };
  const search = () => {
    const input = document.querySelector("search-view .search-input__field");
    if (!(input instanceof HTMLInputElement)) throw new Error("Search input unavailable");
    input.focus();
    input.value = "Eminem Lose Yourself";
    input.dispatchEvent(new Event("input", { bubbles: true }));
  };
  const measure = async (name, ms, midpoint) => {
    const start = performance.now();
    const startedAt = now();
    const intervals = [];
    let previous;
    let frame;
    let running = true;
    const tick = (time) => {
      if (!running) return;
      if (previous !== undefined) intervals.push(time - previous);
      previous = time;
      frame = requestAnimationFrame(tick);
    };
    frame = requestAnimationFrame(tick);
    try {
      if (midpoint) {
        await wait(ms / 2);
        midpoint();
        await wait(Math.max(0, start + ms - performance.now()));
      } else await wait(ms);
    } finally {
      running = false;
      cancelAnimationFrame(frame);
      intervals.sort((a, b) => a - b);
      const percentile = (p) =>
        intervals.length ? intervals[Math.ceil(p * intervals.length) - 1] : null;
      result.periods.push({
        name,
        startedAt,
        endedAt: now(),
        durationMs: performance.now() - start,
        frames: intervals.length,
        medianMs: percentile(0.5),
        p95Ms: percentile(0.95),
        p99Ms: percentile(0.99),
        fractionOver33ms: intervals.length
          ? intervals.filter((value) => value > 33).length / intervals.length
          : null,
      });
    }
    if (!intervals.length) throw new Error("No animation frames received");
  };
  const measurePhases = async (phases) => {
    const intervals = [];
    let previous;
    let frame;
    let running = true;
    const tick = (time) => {
      if (!running) return;
      if (previous !== undefined) intervals.push(time - previous);
      previous = time;
      frame = requestAnimationFrame(tick);
    };
    frame = requestAnimationFrame(tick);
    const records = [];
    try {
      for (const phase of phases) {
        const phaseStart = performance.now();
        const phaseStartedAt = now();
        const from = intervals.length;
        if (phase.run) await phase.run();
        await wait(Math.max(0, phaseStart + phase.ms - performance.now()));
        const slice = intervals.slice(from).sort((a, b) => a - b);
        const percentile = (p) => (slice.length ? slice[Math.ceil(p * slice.length) - 1] : null);
        records.push({
          name: phase.name,
          startedAt: phaseStartedAt,
          endedAt: now(),
          durationMs: performance.now() - phaseStart,
          frames: slice.length,
          medianMs: percentile(0.5),
          p95Ms: percentile(0.95),
          p99Ms: percentile(0.99),
          fractionOver33ms: slice.length
            ? slice.filter((value) => value > 33).length / slice.length
            : null,
        });
        result.periods.push(records[records.length - 1]);
      }
    } finally {
      running = false;
      cancelAnimationFrame(frame);
    }
    if (!intervals.length) throw new Error("No animation frames received");
    return records;
  };
  try {
    if (document.visibilityState !== "visible") throw new Error("WebView is not visible");
    if (playing()) throw new Error("Baseline requires paused playback");
    await measure("baseline", 5000);
    search();
    let row;
    await until(
      () => {
        row = [
          ...document.querySelectorAll("search-view track-row:not(.track-list__row--leaving)"),
        ].find((item) => {
          const button = item.querySelector(".track-row__button");
          const title = item.querySelector(".track-row__title")?.textContent?.toLowerCase() ?? "";
          const artist = item.querySelector(".track-row__artist")?.textContent?.toLowerCase() ?? "";
          return (
            item.track?.id &&
            item.track.playable !== false &&
            button &&
            !button.disabled &&
            button.getClientRects().length > 0 &&
            title.includes("lose yourself") &&
            artist.includes("eminem")
          );
        });
        return !!row;
      },
      30000,
      "Matching playable track not found",
    );
    const title = row.track.title;
    const artist = row.track.artist;
    const selected = () => {
      const current = document.querySelector("now-playing");
      return current?.getAttribute("title") === title && current?.getAttribute("artist") === artist;
    };
    const heroBefore = document.querySelector(".search-view__artist-hero");
    row.querySelector(".track-row__button").click();
    await until(
      () => selected() && playing() && Number.isFinite(progress()),
      30000,
      "Playback did not start",
    );
    const initial = progress();
    await until(
      () => playing() && progress() > initial,
      15000,
      "Playback progress did not advance",
    );
    const seek = async (ratio) => {
      const range = document.querySelector(".track-progress .range");
      const total = duration();
      if (!range || !(total > 0)) throw new Error("Seek range unavailable");
      const rect = range.getBoundingClientRect();
      if (rect.width <= 0) throw new Error("Seek range unavailable");
      const clientX = rect.left + rect.width * ratio;
      const clientY = rect.top + rect.height / 2;
      const pointerId = 1;
      // Stub pointer capture because synthetic events have no active pointer.
      range.setPointerCapture = () => {};
      range.hasPointerCapture = () => false;
      range.releasePointerCapture = () => {};
      try {
        range.dispatchEvent(
          new PointerEvent("pointerdown", {
            pointerId,
            isPrimary: true,
            bubbles: true,
            cancelable: true,
            pointerType: "mouse",
            clientX,
            clientY,
          }),
        );
        range.dispatchEvent(
          new PointerEvent("pointerup", {
            pointerId,
            isPrimary: true,
            bubbles: true,
            cancelable: true,
            pointerType: "mouse",
            clientX,
            clientY,
          }),
        );
      } finally {
        delete range.setPointerCapture;
        delete range.hasPointerCapture;
        delete range.releasePointerCapture;
      }
      const target = ratio * total;
      await until(() => progress() >= target - 2, 5000, "Seek did not reach target");
      const reached = progress();
      await until(() => progress() > reached + 1, 8000, "Seek did not advance progress");
    };
    const phases = [
      {
        name: "queue",
        ms: 5000,
        run: async () => {
          let hero = document.querySelector(".search-view__artist-hero");
          if (!hero && heroBefore && heroBefore.isConnected) hero = heroBefore;
          if (!(hero instanceof Element)) throw new Error("Artist queue unavailable");
          const shuffleBtn = hero.querySelector(".search-view__artist-shuffle");
          if (shuffleBtn && shuffleBtn.hasAttribute("toggled")) shuffleBtn.click();
          hero.click();
          await until(() => playing(), 10000, "Playback did not start");
        },
      },
      {
        name: "next",
        ms: 8000,
        run: async () => {
          const deadline = performance.now() + 6000;
          let done = 0;
          for (let i = 0; i < 3; i += 1) {
            if (done >= 2 && performance.now() > deadline) break;
            const before = nowPlayingKey();
            const button = document.querySelector("transport-controls .transport-next");
            if (!button) throw new Error("Next control unavailable");
            button.click();
            await until(
              () => nowPlayingKey() !== before && playing(),
              4500,
              "Queue did not advance",
            );
            done += 1;
          }
          if (done < 2) throw new Error("Queue did not advance");
        },
      },
      {
        name: "playback",
        ms: 4000,
        run: async () => {
          const input = document.querySelector("search-view .search-input__field");
          if (!(input instanceof HTMLInputElement)) throw new Error("Search input unavailable");
          document.body.dispatchEvent(
            new PointerEvent("pointerdown", {
              bubbles: true,
              pointerId: 1,
              isPrimary: true,
              clientX: 1,
              clientY: 1,
            }),
          );
          input.blur();
          input.focus();
          await until(
            () => document.querySelector("search-view .search-view__popup:not([hidden])"),
            4000,
            "Search popup did not open during playback",
          );
        },
      },
      {
        name: "seek",
        ms: 13000,
        run: async () => {
          await seek(0.25);
          await seek(0.65);
        },
      },
    ];
    await measurePhases(phases);
    if (!playing() || document.visibilityState !== "visible")
      throw new Error("Playback or visibility interrupted");
    const toggle = document.querySelector("transport-controls .transport-toggle");
    if (!toggle || toggle.getAttribute("label") !== "Pause")
      throw new Error("Pause control unavailable");
    toggle.click();
    await until(() => !playing(), 5000, "Pause was not confirmed");
    result.status = "success";
  } catch (error) {
    // Only errors constructed above are emitted; page exceptions may contain sensitive data.
    const safe = new Set([
      "WebView is not visible",
      "Baseline requires paused playback",
      "Search input unavailable",
      "No animation frames received",
      "Matching playable track not found",
      "Playback did not start",
      "Playback progress did not advance",
      "Playback or visibility interrupted",
      "Search popup did not open during playback",
      "Pause control unavailable",
      "Pause was not confirmed",
      "Artist queue unavailable",
      "Next control unavailable",
      "Queue did not advance",
      "Seek range unavailable",
      "Seek did not reach target",
      "Seek did not advance progress",
    ]);
    result.errors.push(safe.has(error?.message) ? error.message : "Unexpected page error");
    result.status = "error";
  }
  return result;
}

try {
  const response = await fetch("http://127.0.0.1:9222/json/list", {
    signal: AbortSignal.timeout(5000),
  });
  if (!response.ok) throw new Error("CDP discovery failed");
  const targets = await response.json();
  if (!Array.isArray(targets)) throw new Error("Invalid CDP discovery response");
  const matches = [];
  for (const target of targets) {
    if (target.type !== "page" || typeof target.webSocketDebuggerUrl !== "string") continue;
    let ws;
    try {
      ws = await connect(target.webSocketDebuggerUrl);
      const send = client(ws);
      const valid = await evaluate(
        send,
        `Boolean(window.__TAURI__ && document.querySelector('search-view') && document.querySelector('gradient-canvas'))`,
      );
      if (valid) {
        matches.push({ ws, send });
        continue;
      }
    } catch {
      // Ignore inaccessible targets without exposing their details.
    }
    ws?.close();
  }
  if (matches.length !== 1) throw new Error("Expected exactly one matching Tauri WebView");
  const result = await evaluate(matches[0].send, `(${benchmark.toString()})()`, 120000);
  if (!result || !Array.isArray(result.errors) || !Array.isArray(result.periods))
    throw new Error("Invalid benchmark result");
  const number = (value) => (typeof value === "number" && Number.isFinite(value) ? value : null);
  const timestamp = (value) =>
    typeof value === "string" && /^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z$/.test(value)
      ? value
      : null;
  report.viewport = Object.fromEntries(
    ["width", "height", "devicePixelRatio"].map((key) => [key, number(result.viewport?.[key])]),
  );
  const periodNames = new Set(["baseline", "queue", "next", "playback", "seek"]);
  report.periods = result.periods
    .slice(0, 8)
    .map((period) => ({
      name: periodNames.has(period?.name) ? period.name : null,
      startedAt: timestamp(period?.startedAt),
      endedAt: timestamp(period?.endedAt),
      ...Object.fromEntries(
        ["durationMs", "frames", "medianMs", "p95Ms", "p99Ms", "fractionOver33ms"].map((key) => [
          key,
          number(period?.[key]),
        ]),
      ),
    }));
  const allowedErrors = new Set([
    "WebView is not visible",
    "Baseline requires paused playback",
    "Search input unavailable",
    "No animation frames received",
    "Matching playable track not found",
    "Playback did not start",
    "Playback progress did not advance",
    "Playback or visibility interrupted",
    "Search popup did not open during playback",
    "Pause control unavailable",
    "Pause was not confirmed",
    "Artist queue unavailable",
    "Next control unavailable",
    "Queue did not advance",
    "Seek range unavailable",
    "Seek did not reach target",
    "Seek did not advance progress",
    "Unexpected page error",
  ]);
  report.errors = result.errors
    .slice(0, 10)
    .map((error) => (allowedErrors.has(error) ? error : "Unexpected page error"));
  report.status =
    result.status === "success" && report.errors.length === 0 && report.periods.length >= 2
      ? "success"
      : "error";
} catch (error) {
  const safe = new Set([
    "CDP discovery failed",
    "Invalid CDP discovery response",
    "Expected exactly one matching Tauri WebView",
    "CDP command timed out",
    "CDP connection closed",
    "CDP command failed",
    "Page evaluation failed",
    "Invalid benchmark result",
  ]);
  report.errors.push(
    safe.has(error?.message) ? error.message : "CDP discovery or connection failed",
  );
} finally {
  for (const ws of sockets) ws.close();
  console.log(JSON.stringify(report));
  if (report.status !== "success") process.exitCode = 1;
}
