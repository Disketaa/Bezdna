import { player, type Track } from "../core/ipc";

const playbackTimings: string[] = [];

export function recordPlaybackTiming(stage: string, fields: Record<string, unknown>): void {
  if (playbackTimings.length >= 256) playbackTimings.shift();
  playbackTimings.push(
    `${new Date().toISOString()} [PLAYBACK_TRANSITION] ${stage} ${JSON.stringify(fields)}`,
  );
}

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

interface SourceEligibility {
  pool: number;
  after_queue_and_cooldown: number;
  after_language: number;
  after_fatigue: number;
  discovery_selected: number;
  discovery_rejected: number;
  inserted: number;
}

interface EligibilityDiagnostics {
  raw: number;
  requested: number;
  queue_excluded: number;
  cooldown_excluded: number;
  after_queue_and_cooldown: number;
  after_ranking: number;
  after_language: number;
  after_fatigue: number;
  discovery_eligible: number;
  inserted: number;
  anchor_language_blocked: boolean;
  sources?: Record<string, SourceEligibility>;
}

interface DiveDiagnostics {
  state?: string | null;
  generation_id: number;
  pool_remaining: number;
  buffer_len: number;
  manual_queue_len: number;
  played_history_len: number;
  refill_count: number;
  stale_tasks_cancelled: number;
  duplicate_count: number;
  manual_queue_mutations: number;
  buffer_starvation_count: number;
  total_api_requests: number;
  cache_hit_rate?: number | null;
  last_refill_latency_ms?: number | null;
  eligibility: EligibilityDiagnostics;
}

interface DiveLogEntry {
  timestamp_ms: number;
  level: string;
  message: string;
}

function isoFromMs(timestampMs: number): string {
  return new Date(timestampMs).toISOString();
}

function valueOrNone(value: string | number | null | undefined): string {
  return value === null || value === undefined ? "none" : String(value);
}

function compactValue(value: unknown): string | undefined {
  if (value === null || value === undefined) return undefined;
  if (typeof value === "object") {
    if (Array.isArray(value)) return value.length ? JSON.stringify(value) : undefined;
    const json = JSON.stringify(value, (_key, nested) => (nested === null ? undefined : nested));
    return json === "{}" ? undefined : json;
  }
  return String(value)
    .replace(/^Some\((.*)\)$/, "$1")
    .replace(/^None$/, "none");
}

function traceId(value: unknown): string | undefined {
  if (!Array.isArray(value) || value.some((part) => typeof part !== "number")) {
    return compactValue(value);
  }
  const hex = value.map((part) => Number(part).toString(16).padStart(2, "0")).join("");
  return hex.length === 32
    ? `${hex.slice(0, 8)}-${hex.slice(8, 12)}-${hex.slice(12, 16)}-${hex.slice(16, 20)}-${hex.slice(20)}`
    : hex;
}

function stateName(value: unknown): string {
  if (typeof value === "string") return value;
  if (value && typeof value === "object" && !Array.isArray(value)) {
    const state = (value as { state?: unknown }).state;
    const detail = (value as { detail?: unknown }).detail;
    return [compactValue(state), compactValue(detail)].filter(Boolean).join(":") || "none";
  }
  return compactValue(value) ?? "none";
}

function cleanLogMessage(message: string): string {
  return message
    .replace(/Some\(([^()]*)\)/g, "$1")
    .replace(/None/g, "none")
    .replace(/([A-Za-z]+)::([A-Za-z]+)/g, "$1.$2")
    .replace(/\s+/g, " ")
    .trim();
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

/**
 * The audit is intentionally a plain-text report with machine-readable JSONL
 * sections instead of indented JSON documents. Every diagnostic value is
 * preserved, but the output stays compact and greppable.
 */
function appendDiagnostics(lines: string[], diagnostics: DiveDiagnostics): void {
  const eligibility = diagnostics.eligibility;
  lines.push(
    "",
    "[DIVE DIAGNOSTICS]",
    `state=${stateName(diagnostics.state)} generation=${diagnostics.generation_id}` +
      ` pool=${diagnostics.pool_remaining} buffer=${diagnostics.buffer_len}` +
      ` manual_queue=${diagnostics.manual_queue_len} played=${diagnostics.played_history_len}`,
    `refills=${diagnostics.refill_count} stale_cancelled=${diagnostics.stale_tasks_cancelled}` +
      ` duplicates=${diagnostics.duplicate_count}` +
      ` manual_mutations=${diagnostics.manual_queue_mutations}` +
      ` starvations=${diagnostics.buffer_starvation_count}` +
      ` api_requests=${diagnostics.total_api_requests}` +
      ` cache_hit_rate=${valueOrNone(diagnostics.cache_hit_rate)}` +
      ` last_refill_ms=${valueOrNone(diagnostics.last_refill_latency_ms)}`,
    `eligibility: raw=${eligibility.raw} requested=${eligibility.requested}` +
      ` queue_excluded=${eligibility.queue_excluded}` +
      ` cooldown_excluded=${eligibility.cooldown_excluded}` +
      ` after_queue_cooldown=${eligibility.after_queue_and_cooldown}` +
      ` after_ranking=${eligibility.after_ranking}` +
      ` after_language=${eligibility.after_language}` +
      ` after_fatigue=${eligibility.after_fatigue}` +
      ` discovery_eligible=${eligibility.discovery_eligible}` +
      ` inserted=${eligibility.inserted}` +
      ` anchor_language_blocked=${eligibility.anchor_language_blocked}`,
  );
  const sources = Object.entries(eligibility.sources ?? {}).sort(([left], [right]) =>
    left.localeCompare(right),
  );
  if (sources.length === 0) {
    lines.push("sources: none");
    return;
  }
  for (const [name, source] of sources) {
    lines.push(
      `source ${name}: pool=${source.pool}` +
        ` after_queue_cooldown=${source.after_queue_and_cooldown}` +
        ` after_language=${source.after_language}` +
        ` after_fatigue=${source.after_fatigue}` +
        ` discovery_selected=${source.discovery_selected}` +
        ` discovery_rejected=${source.discovery_rejected}` +
        ` inserted=${source.inserted}`,
    );
  }
}

function appendTrace(lines: string[], trace: { version?: number; events: TraceRecord[] }): void {
  lines.push(
    "",
    `[IN-MEMORY TRACE] version=${trace.version ?? "?"}` +
      ` events=${trace.events.length} format=jsonl`,
    "[one compact JSON object per line, oldest first]",
  );
  const stageCounts = new Map<string, number>();
  for (const record of trace.events) {
    const stage = record.event.stage;
    stageCounts.set(stage, (stageCounts.get(stage) ?? 0) + 1);
  }
  if (stageCounts.size > 0) {
    const summary = [...stageCounts.entries()]
      .sort(([left], [right]) => left.localeCompare(right))
      .map(([stage, count]) => `${stage}=${count}`)
      .join(" ");
    lines.push(`[TRACE STAGES] ${summary}`);
  }
  for (const record of trace.events) {
    lines.push(JSON.stringify(record));
  }
}

function appendDiveLog(lines: string[], entries: DiveLogEntry[]): void {
  lines.push(
    "",
    `[DIVE LOG] entries=${entries.length} format=text`,
    "[<iso timestamp> [<level>] <message>]",
  );
  for (const entry of entries) {
    lines.push(
      `${isoFromMs(entry.timestamp_ms)} [${entry.level}] ${entry.message.replace(/\r?\n/g, "\\n")}`,
    );
  }
}

function compactFields(value: unknown, prefix = ""): string[] {
  if (value === null || value === undefined) return [];
  if (typeof value === "object") {
    return Object.entries(value).flatMap(([key, item]) =>
      compactFields(item, prefix ? `${prefix}.${key}` : key),
    );
  }
  const text = String(value);
  return [`${prefix}=${/\s|["=]/.test(text) ? JSON.stringify(text) : text}`];
}

function appendCompactTrace(lines: string[], trace: { events: TraceRecord[] }): void {
  type Group = {
    first: number;
    last: number;
    count: number;
    fields: Map<string, string[]>;
    stages: Set<string>;
  };
  type Exclusions = { first: number; last: number; ordinals: Map<string, number>; count: number };
  const contexts = new Map<
    string,
    { label: string; session: string; generation: string; revision: string }
  >();
  const candidates = new Map<string, Group>();
  const exclusions = new Map<string, Exclusions>();
  const output: { time: number; text: () => string }[] = [];
  const sorted = [...trace.events].sort((a, b) => a.timestamp_unix_ms - b.timestamp_unix_ms);
  for (const [index, record] of sorted.entries()) {
    const event = record.event as unknown as Record<string, unknown>;
    const session = traceId(event.session_id) ?? "unknown";
    const generation = traceId(event.generation_id) ?? "unknown";
    const revision = compactValue(event.anchor_revision) ?? "unknown";
    const contextKey =
      session === "unknown" || generation === "unknown" || revision === "unknown"
        ? `unknown/${index}`
        : `${session}/${generation}/${revision}`;
    let context = contexts.get(contextKey);
    if (!context) {
      context = { label: `g${contexts.size + 1}`, session, generation, revision };
      contexts.set(contextKey, context);
    }
    const label = context.label;
    const detail = event.detail as Record<string, unknown> | null;
    const kind = detail?.kind;
    const time = record.timestamp_unix_ms;
    if (kind === "exclusion" && detail?.candidate_ordinal != null) {
      const reason = String(detail.reason ?? "unknown");
      const key = `${contextKey}/${reason}`;
      let group = exclusions.get(key);
      if (!group) {
        group = { first: time, last: time, ordinals: new Map(), count: 0 };
        exclusions.set(key, group);
        const captured = group;
        output.push({
          time,
          text: () =>
            `${isoFromMs(captured.first)} [${label} exclusion] reason=${reason} count=${captured.count} unique=${captured.ordinals.size} through=${isoFromMs(captured.last)} ordinals=${[...captured.ordinals].map(([ordinal, count]) => (count > 1 ? `${ordinal}x${count}` : ordinal)).join(",")}`,
        });
      }
      group.last = time;
      group.count++;
      const ordinal = String(detail.candidate_ordinal);
      group.ordinals.set(ordinal, (group.ordinals.get(ordinal) ?? 0) + 1);
      continue;
    }
    if (kind === "candidate_data" && detail?.candidate_ordinal != null) {
      const key = `${contextKey}/${detail.candidate_ordinal}`;
      let group = candidates.get(key);
      if (!group) {
        group = { first: time, last: time, count: 0, fields: new Map(), stages: new Set() };
        candidates.set(key, group);
        const captured = group;
        output.push({
          time,
          text: () =>
            `${isoFromMs(captured.first)} [${label} candidate] through=${isoFromMs(captured.last)} observations=${captured.count} stages=${[...captured.stages].join(",")} ${[...captured.fields].map(([name, values]) => `${name}=${values.join("->")}`).join(" ")}`,
        });
      }
      group.last = time;
      group.count++;
      group.stages.add(String(event.stage));
      const candidateDetail =
        detail.genre_match === null ? { ...detail, genre_match: "unknown" } : detail;
      const metadata = { ...event };
      delete metadata.session_id;
      delete metadata.generation_id;
      delete metadata.anchor_revision;
      delete metadata.stage;
      delete metadata.detail;
      for (const field of [
        ...compactFields(candidateDetail),
        ...compactFields(metadata, "event"),
      ]) {
        const separator = field.indexOf("=");
        const name = field.slice(0, separator);
        if (name === "kind") continue;
        const value = field.slice(separator + 1);
        const values = group.fields.get(name) ?? [];
        if (values.at(-1) !== value) values.push(value);
        group.fields.set(name, values);
      }
      continue;
    }
    const rest = { ...event };
    delete rest.session_id;
    delete rest.generation_id;
    delete rest.anchor_revision;
    delete rest.detail;
    const fields = [...compactFields(rest), ...compactFields(detail)];
    output.push({ time, text: () => `${isoFromMs(time)} [${label}] ${fields.join(" ")}` });
  }
  lines.push("", `[COMPACT TRACE] events=${trace.events.length} oldest_first=true`);
  for (const context of contexts.values()) {
    lines.push(
      `[context ${context.label}] session=${context.session} generation=${context.generation} revision=${context.revision}`,
    );
  }
  lines.push(...output.sort((a, b) => a.time - b.time).map((entry) => entry.text()));
}

function appendCompactLog(lines: string[], entries: DiveLogEntry[]): void {
  lines.push("", `[COMPACT LOG] entries=${entries.length} oldest_first=true`);
  lines.push(
    "[generation mapping] log numeric generations and trace UUID generations are independent; mapping=unknown",
  );
  let group:
    | {
        revision: string;
        first: number;
        last: number;
        count: number;
        counts: Map<string, number>;
        examples: string[];
        identities: Set<string>;
      }
    | undefined;
  let repeated: { first: number; last: number; count: number; text: string } | undefined;
  const flushRepeated = () => {
    if (!repeated) return;
    lines.push(
      `${isoFromMs(repeated.first)} ${repeated.text}${repeated.count > 1 ? ` repeats=${repeated.count} through=${isoFromMs(repeated.last)}` : ""}`,
    );
    repeated = undefined;
  };
  const flush = () => {
    if (!group) return;
    const counts = [...group.counts].map(([key, count]) => `${key}:${count}`).join(",");
    lines.push(
      `${isoFromMs(group.first)} [language pass] through=${isoFromMs(group.last)} revision=${group.revision} generation=unknown count=${group.count} unique_identified=${group.identities.size} decisions=${counts} examples=${group.examples.join(" | ")}`,
    );
    group = undefined;
  };
  for (const entry of [...entries].sort((a, b) => a.timestamp_ms - b.timestamp_ms)) {
    let message = cleanLogMessage(entry.message);
    if (message.includes("[LANGUAGE_GATE]") && message.includes("candidate decision")) {
      flushRepeated();
      const revision = /\brevision=([^\s]+)/.exec(message)?.[1];
      if (!revision || (group && group.revision !== revision)) flush();
      if (!revision) {
        lines.push(`${isoFromMs(entry.timestamp_ms)} [${entry.level}] ${message}`);
        continue;
      }
      group ??= {
        revision,
        first: entry.timestamp_ms,
        last: entry.timestamp_ms,
        count: 0,
        counts: new Map(),
        examples: [],
        identities: new Set(),
      };
      group.last = entry.timestamp_ms;
      group.count++;
      const decision = [
        "anchor_status",
        "anchor_language",
        "candidate_status",
        "candidate_language",
        "eligible",
      ]
        .map((key) => `${key}=${new RegExp(`\\b${key}=([^\\s]+)`).exec(message)?.[1] ?? "unknown"}`)
        .join("/");
      group.counts.set(decision, (group.counts.get(decision) ?? 0) + 1);
      const identity =
        /\bcanonical_key=("[^"]*"|[^\s]+)/.exec(message)?.[1] ??
        /\bcandidate_ordinal=([^\s]+)/.exec(message)?.[1];
      if (identity && identity !== "none" && !group.identities.has(identity)) {
        group.identities.add(identity);
        if (group.examples.length < 3) group.examples.push(message);
      }
      continue;
    }
    flush();
    const start = message.indexOf("EligibilityDiagnostics {");
    if (start !== -1) {
      const open = message.indexOf("{", start);
      let depth = 0;
      let end = open;
      for (; end < message.length; end++) {
        if (message[end] === "{") depth++;
        if (message[end] === "}") {
          depth--;
          if (depth === 0) break;
        }
      }
      if (end < message.length) {
        const payload = message.slice(open + 1, end);
        const sourceStart = payload.search(/\bsources:\s*\{/);
        const topLevel = sourceStart < 0 ? payload : payload.slice(0, sourceStart);
        const counters = topLevel
          .split(/,\s*(?=[a-z_]+:)/)
          .map((part) => part.trim())
          .filter((part) => /^[a-z_]+:\s*(?:\d+|true|false)\s*$/.test(part))
          .map((part) => part.replace(/:\s*/, "="));
        const sources: string[] = [];
        if (sourceStart >= 0) {
          const sourceText = payload.slice(sourceStart);
          const pattern = /(?:"([^"]+)"|([\w.-]+))\s*:\s*SourceEligibility\s*\{([^{}]*)\}/g;
          for (const match of sourceText.matchAll(pattern)) {
            const name = match[1] ?? match[2];
            for (const field of (match[3] ?? "").matchAll(/([a-z_]+):\s*(\d+)/g)) {
              sources.push(`source.${name}.${field[1]}=${field[2]}`);
            }
          }
          if (sources.length === 0 && !/^sources:\s*\{\s*\}/.test(sourceText)) {
            sources.push(`sources_unparsed=${JSON.stringify(sourceText)}`);
          }
        }
        message = `${message.slice(0, start)}eligibility ${[...counters, ...sources].join(" ")}${message.slice(end + 1)}`;
      }
    }
    const text = `[${entry.level}] ${message}`;
    if (message.includes("eligibility ") && repeated?.text === text) {
      repeated.count++;
      repeated.last = entry.timestamp_ms;
    } else {
      flushRepeated();
      if (message.includes("eligibility "))
        repeated = { first: entry.timestamp_ms, last: entry.timestamp_ms, count: 1, text };
      else lines.push(`${isoFromMs(entry.timestamp_ms)} ${text}`);
    }
  }
  flush();
  flushRepeated();
}

function appendCompactEligibility(lines: string[], diagnostics: DiveDiagnostics): void {
  const e = diagnostics.eligibility;
  const sources = Object.entries(e.sources ?? {})
    .map(([name, source]) => `${name}:${source.inserted}/${source.pool}`)
    .join(",");
  lines.push(
    `[eligibility] raw=${e.raw} queue=${e.queue_excluded} cooldown=${e.cooldown_excluded}` +
      ` ranking=${e.after_ranking} language=${e.after_language} fatigue=${e.after_fatigue}` +
      ` discovery=${e.discovery_eligible} inserted=${e.inserted}` +
      ` blocked=${e.anchor_language_blocked} sources=${sources || "none"}`,
  );
}

export async function copyQueueLog(mode: "compact" | "full" = "compact"): Promise<void> {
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
  const trace = JSON.parse(traceJson) as { version?: number; events: TraceRecord[] };
  const now = new Date().toISOString();
  const lines = [
    `${now} [QUEUE] ${queue.entries.length} tracks | current: ${queue.current_index ?? "none"} | revision: ${queue.revision}`,
  ];
  queue.entries.forEach((entry, index) => {
    lines.push(
      `${now} [QUEUE] ${index === queue.current_index ? "> " : "  "}${index}: ${entry.track.artist} — ${entry.track.title} | ${entry.origin} | ${entry.track.id} | entry=${entry.id}`,
    );
  });
  for (const record of mode === "compact"
    ? [...trace.events].sort((a, b) => a.timestamp_unix_ms - b.timestamp_unix_ms)
    : trace.events) {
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
  if (mode === "full") {
    lines.push(
      "",
      "[AUDIT] Snapshots are collected independently. In-memory history is bounded and may be incomplete.",
    );
    appendDiagnostics(lines, diagnostics);
    appendTrace(lines, trace);
    try {
      const debugLog = (await api.core.invoke("dive_log_snapshot")) as DiveLogEntry[];
      appendDiveLog(lines, debugLog);
    } catch (error) {
      lines.push("", `[DIVE LOG UNAVAILABLE] ${String(error)}`);
    }
  } else {
    lines.push(
      "",
      "[COMPACT AUDIT] Null fields omitted. Candidate acceptance and queue insertion are separate events.",
    );
    lines.push(
      `history=${trace.events.length} retained=true note=history may be truncated by bounded in-memory limits`,
    );
    appendCompactEligibility(lines, diagnostics);
    appendCompactTrace(lines, trace);
    try {
      const debugLog = (await api.core.invoke("dive_log_snapshot")) as DiveLogEntry[];
      appendCompactLog(lines, debugLog);
    } catch (error) {
      lines.push(`[DIVE LOG UNAVAILABLE] ${String(error)}`);
    }
  }
  lines.push("", "[PLAYBACK TIMINGS]", ...playbackTimings);
  await navigator.clipboard.writeText(lines.join("\n"));
}
