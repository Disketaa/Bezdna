import { writeFile } from "node:fs/promises";

// Anchor names describe the intended sampling neighborhoods, not track languages.
const anchorNames = ["Кино", "Земфира", "Сплин", "Radiohead", "Adele", "Coldplay"];
const relatedLimit = 4;
const trackLimit = 4;
const output = new URL("./language-real-candidates.json", import.meta.url);
let lastRequest = 0;
let requestCount = 0;

async function get(path) {
  const wait = Math.max(0, 350 - (Date.now() - lastRequest));
  if (wait) await new Promise((resolve) => setTimeout(resolve, wait));
  lastRequest = Date.now();
  requestCount++;
  const response = await fetch(`https://api.deezer.com${path}`, {
    signal: AbortSignal.timeout(15000),
    headers: { Accept: "application/json" },
  });
  if (!response.ok) throw new Error(`Deezer HTTP ${response.status} for ${path}; stopping`);
  const body = await response.json();
  if (body.error)
    throw new Error(`Deezer API error for ${path}: ${JSON.stringify(body.error)}; stopping`);
  return body;
}

function dataArray(body, path) {
  if (!Array.isArray(body.data)) throw new Error(`Missing data array for ${path}`);
  return body.data;
}

async function main() {
  const anchors = [];
  const candidates = [];
  for (const name of anchorNames) {
    const searchPath = `/search/artist?q=${encodeURIComponent(name)}&limit=25`;
    const results = dataArray(await get(searchPath), searchPath);
    const match = results.find(
      (artist) => artist.name?.toLocaleLowerCase() === name.toLocaleLowerCase(),
    );
    if (!match || !Number.isSafeInteger(match.id) || match.id <= 0) {
      throw new Error(`No exact artist match for ${name}`);
    }
    const verified = await get(`/artist/${match.id}`);
    if (verified.id !== match.id || verified.name !== match.name) {
      throw new Error(`Artist verification failed for ${name}`);
    }
    const anchor = { id: verified.id, name: verified.name };
    anchors.push(anchor);
    const relatedPath = `/artist/${anchor.id}/related?limit=${relatedLimit}`;
    const related = dataArray(await get(relatedPath), relatedPath).slice(0, relatedLimit);
    for (const [relatedIndex, artist] of related.entries()) {
      if (!Number.isSafeInteger(artist.id) || artist.id <= 0 || typeof artist.name !== "string") {
        throw new Error(`Invalid related artist for ${anchor.name}`);
      }
      const topPath = `/artist/${artist.id}/top?limit=${trackLimit}`;
      const tracks = dataArray(await get(topPath), topPath).slice(0, trackLimit);
      for (const [trackIndex, track] of tracks.entries()) {
        if (
          !Number.isSafeInteger(track.id) ||
          track.id <= 0 ||
          !Number.isSafeInteger(track.artist?.id) ||
          track.artist.id <= 0 ||
          typeof track.title !== "string" ||
          typeof track.artist.name !== "string" ||
          !Number.isFinite(track.duration) ||
          track.duration <= 0
        ) {
          throw new Error(`Invalid track metadata for ${topPath} at index ${trackIndex}`);
        }
        candidates.push({
          provider: "deezer",
          track_id: track.id,
          primary_artist_id: track.artist.id,
          title: track.title,
          artist: track.artist.name,
          duration_seconds: track.duration,
          anchor,
          related_artist: { id: artist.id, name: artist.name },
          related_index: relatedIndex,
          track_index: trackIndex,
        });
      }
    }
  }
  if (candidates.length < 80 || candidates.length > 120) {
    throw new Error(`Collected ${candidates.length} candidates, outside the required 80-120 range`);
  }
  const result = {
    source: "https://api.deezer.com",
    collected_at: new Date().toISOString(),
    sampling: {
      related_limit: relatedLimit,
      tracks_per_related_artist: trackLimit,
      request_count: requestCount,
    },
    anchors,
    candidates,
  };
  await writeFile(output, `${JSON.stringify(result, null, 2)}\n`, { flag: "wx" });
  console.log(
    `Wrote ${candidates.length} occurrences to ${output.pathname} (${requestCount} requests)`,
  );
  console.log(`Anchors: ${anchors.map((anchor) => `${anchor.name} (${anchor.id})`).join(", ")}`);
}

main().catch((error) => {
  console.error(error);
  process.exitCode = 1;
});
