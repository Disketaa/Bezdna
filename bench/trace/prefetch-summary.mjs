import { createReadStream } from "node:fs";
import { createInterface } from "node:readline";
import { pathToFileURL } from "node:url";

export async function summarizePrefetch(lines) {
  const plays = new Map();
  const previousPlays = [];
  let malformedLines = 0;
  for await (const line of lines) {
    if (!line.trim()) continue;
    let event;
    try {
      event = JSON.parse(line);
    } catch {
      malformedLines++;
      continue;
    }
    if (!Number.isSafeInteger(event?.play_seq) || event.play_seq <= 0) continue;
    const play = plays.get(event.play_seq) ?? {};
    if (event.event === "playback_transition") {
      // Start a new record when another app run reuses a playback sequence.
      if (event.stage === "authorize_entry") {
        if (play.outcome) previousPlays.push(play);
        plays.set(event.play_seq, {});
        continue;
      }
      if (event.stage === "prefetch_hit") play.outcome = "hit";
      if (event.stage === "prefetch_miss") play.outcome = "miss";
    } else if (event.event === "playback_ready") {
      const provider = /^(ym|sc):/.exec(event.track_id)?.[1];
      if (provider) play.provider = provider;
    } else if (
      event.event === "playback_audio_initialized" &&
      Number.isFinite(event.elapsed_ms) &&
      event.elapsed_ms >= 0
    ) {
      play.initializedMs = event.elapsed_ms;
    }
    plays.set(event.play_seq, play);
  }
  const groups = new Map();
  for (const { outcome, provider = "unknown", initializedMs } of previousPlays.concat(
    Array.from(plays.values()),
  )) {
    if (!outcome) continue;
    const group = groups.get(provider) ?? { hit: 0, miss: 0, hitTimes: [], missTimes: [] };
    group[outcome]++;
    if (initializedMs !== undefined) group[`${outcome}Times`].push(initializedMs);
    groups.set(provider, group);
  }
  const timing = (times) => {
    times.sort((a, b) => a - b);
    const percentile = (p) => times[Math.ceil(times.length * p) - 1] ?? null;
    return { samples: times.length, p50Ms: percentile(0.5), p95Ms: percentile(0.95) };
  };
  return {
    malformedLines,
    providers: Object.fromEntries(
      Array.from(groups, ([provider, group]) => [
        provider,
        {
          hits: group.hit,
          misses: group.miss,
          hitRate: group.hit / (group.hit + group.miss),
          hitInitialization: timing(group.hitTimes),
          missInitialization: timing(group.missTimes),
        },
      ]),
    ),
  };
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const path = process.argv[2];
  if (!path) throw new Error("Usage: node bench/trace/prefetch-summary.mjs <audio.jsonl>");
  const lines = createInterface({ input: createReadStream(path), crlfDelay: Infinity });
  console.log(JSON.stringify(await summarizePrefetch(lines), null, 2));
}
