import { player, type Track } from "../core/ipc";

interface TraceDetail {
  kind: string;
  track_id?: string | null;
  title?: string | null;
  artists?: string[];
  source?: string;
  decision?: { accepted: boolean; reason: string } | null;
  ranking?: { final_score: number } | null;
  event?: string;
}

interface TraceRecord {
  timestamp_unix_ms: number;
  event: { stage: string; detail: TraceDetail | null };
}

interface DiveDiagnostics {
  pool_remaining: number;
  buffer_len: number;
  eligibility: {
    cooldown_excluded: number;
    discovery_eligible: number;
    requested: number;
    inserted: number;
  };
}

function matchesTrack(track: Track, detail: TraceDetail): boolean {
  const [prefix, ...rest] = track.id.split(":");
  const provider = prefix === "ym" ? "yandex" : prefix === "sc" ? "soundcloud" : prefix;
  const identity = rest.length ? `bzd:track:${provider}:${rest.join(":")}` : track.id;
  if (detail.track_id && (detail.track_id === track.id || detail.track_id === identity))
    return true;
  if (detail.track_id) return false;
  return Boolean(
    detail.title &&
    detail.artists?.length &&
    detail.title.toLocaleLowerCase() === track.title.toLocaleLowerCase() &&
    detail.artists.some(
      (artist) => artist.toLocaleLowerCase() === track.artist.toLocaleLowerCase(),
    ),
  );
}

export async function copyQueueLog(detailed = false): Promise<void> {
  const api = (
    window as unknown as {
      __TAURI__?: { core?: { invoke: (command: string) => Promise<unknown> } };
    }
  ).__TAURI__;
  if (!api?.core) throw new Error("Tauri API unavailable");
  const [queue, traceJson, diagnostics] = await Promise.all([
    player.playbackQueueGet(),
    player.diveExportTrace(),
    api.core.invoke("dive_get_diagnostics") as Promise<DiveDiagnostics>,
  ]);
  const trace = JSON.parse(traceJson) as { events: TraceRecord[] };
  const now = new Date().toISOString();
  const lines = [
    `${now} [QUEUE] ${queue.entries.length} tracks | current: ${queue.current_index ?? "none"} | revision: ${queue.revision}`,
  ];
  queue.entries.forEach((entry, index) => {
    lines.push(
      `${now} [QUEUE] ${index === queue.current_index ? "> " : "  "}${index}: ${entry.track.artist} — ${entry.track.title} | ${entry.origin} | ${entry.track.id} | entry=${entry.id}`,
    );
  });
  for (const record of trace.events) {
    const detail = record.event.detail;
    if (!detail || !queue.entries.some((entry) => matchesTrack(entry.track, detail))) continue;
    const fields = [
      detail.title && `${detail.artists?.join(", ") || ""} — ${detail.title}`,
      detail.track_id,
      detail.source && `source=${detail.source}`,
      detail.decision && `decision=${detail.decision.reason}`,
      detail.ranking && `score=${detail.ranking.final_score.toFixed(3)}`,
      detail.event && `event=${detail.event}`,
    ]
      .filter(Boolean)
      .join(" | ");
    lines.push(
      `${new Date(record.timestamp_unix_ms).toISOString()} [${record.event.stage.toUpperCase()}] ${fields}`,
    );
  }
  const { eligibility } = diagnostics;
  lines.push(
    `${now} [DIVE] Pool: ${diagnostics.pool_remaining} | Cooldown excluded: ${eligibility.cooldown_excluded} | Discovery eligible: ${eligibility.discovery_eligible} | Buffer: ${diagnostics.buffer_len} | Last inserted: ${eligibility.inserted}`,
  );
  if (detailed) {
    lines.push(
      "",
      "[AUDIT] Snapshots are collected independently. In-memory history is bounded and may be incomplete.",
    );
    lines.push("", "[ELIGIBILITY AND DIVE DIAGNOSTICS]", JSON.stringify(diagnostics, null, 2));
    lines.push(
      "",
      "[FULL IN-MEMORY TRACE: candidates, decisions, exclusions, refill and playback]",
      JSON.stringify(trace, null, 2),
    );
    try {
      const debugLog = await api.core.invoke("dive_log_snapshot");
      lines.push(
        "",
        "[DIVE DIAGNOSTIC LOG: captured since application start]",
        JSON.stringify(debugLog, null, 2),
      );
    } catch (error) {
      lines.push("", `[DIVE DIAGNOSTIC LOG UNAVAILABLE] ${String(error)}`);
    }
  }
  await navigator.clipboard.writeText(lines.join("\n"));
}
