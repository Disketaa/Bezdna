import assert from "node:assert/strict";
import { test } from "node:test";
import { summarizePrefetch } from "./prefetch-summary.mjs";

test("groups prefetch outcomes and correlates initialization by sequence", async () => {
  const transition = (play_seq, stage) => ({ event: "playback_transition", play_seq, stage });
  const ready = (play_seq, track_id) => ({ event: "playback_ready", play_seq, track_id });
  const initialized = (play_seq, elapsed_ms) => ({
    event: "playback_audio_initialized",
    play_seq,
    elapsed_ms,
  });
  const lines = [
    transition(1, "prefetch_hit"),
    transition(2, "prefetch_miss"),
    ready(2, "ym:12"),
    ready(1, "ym:11"),
    initialized(1, 25),
    initialized(2, 150),
    transition(1, "authorize_entry"),
    transition(1, "prefetch_miss"),
    transition(3, "prefetch_hit"),
    ready(3, "sc:13"),
  ].map((event) => JSON.stringify(event));
  const report = await summarizePrefetch(lines.concat("{broken"));
  assert.equal(report.malformedLines, 1);
  assert.deepEqual(report.providers.ym, {
    hits: 1,
    misses: 1,
    hitRate: 0.5,
    hitInitialization: { samples: 1, p50Ms: 25, p95Ms: 25 },
    missInitialization: { samples: 1, p50Ms: 150, p95Ms: 150 },
  });
  assert.equal(report.providers.unknown.misses, 1);
  assert.deepEqual(report.providers.sc.hitInitialization, { samples: 0, p50Ms: null, p95Ms: null });
});
