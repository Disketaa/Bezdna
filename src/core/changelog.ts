import { updateChangelog, type UpdateChangelog } from "../../update/changelog";
import { getLanguage } from "./i18n";
import { APP_VERSION, formatDisplayVersion } from "./version";

export interface ChangelogRelease {
  version: string;
  publishedAt?: string;
  screenshotUrl?: string;
  entries: Partial<Record<"ru" | "en", UpdateChangelog>>;
}

const GITHUB_RELEASES_URL = "https://api.github.com/repos/Disketaa/Bezdna/releases?per_page=15";
const GITHUB_RAW_BASE = "https://raw.githubusercontent.com/Disketaa/Bezdna";
const RELEASES_CACHE_KEY = "bezdna_changelog_releases_v2";
const RELEASES_CACHE_TTL_MS = 15 * 60 * 1000;
let cachedRemoteReleases: ChangelogRelease[] | null = null;
let cachedLocalPublishedAt: string | undefined;
let remoteFetchPromise: Promise<ChangelogRelease[]> | null = null;

interface CachedReleasesPayload {
  fetchedAt: number;
  localPublishedAt?: string;
  releases: ChangelogRelease[];
}

function readCachedReleases(): CachedReleasesPayload | null {
  try {
    const raw = localStorage.getItem(RELEASES_CACHE_KEY);
    if (!raw) return null;
    const parsed = JSON.parse(raw) as Partial<CachedReleasesPayload>;
    if (typeof parsed.fetchedAt !== "number" || !Array.isArray(parsed.releases)) return null;
    return {
      fetchedAt: parsed.fetchedAt,
      localPublishedAt:
        typeof parsed.localPublishedAt === "string" ? parsed.localPublishedAt : undefined,
      releases: parsed.releases,
    };
  } catch {
    return null;
  }
}

function writeCachedReleases(releases: ChangelogRelease[], localPublishedAt?: string): void {
  try {
    const payload: CachedReleasesPayload = { fetchedAt: Date.now(), localPublishedAt, releases };
    localStorage.setItem(RELEASES_CACHE_KEY, JSON.stringify(payload));
  } catch {
    // ignore storage quota errors
  }
}

const READ_VERSIONS_KEY = "bezdna:read-changelog-versions";

export function loadReadVersions(): Set<string> {
  try {
    const raw = localStorage.getItem(READ_VERSIONS_KEY);
    if (!raw) return new Set();
    const parsed: unknown = JSON.parse(raw);
    return Array.isArray(parsed)
      ? new Set(parsed.filter((v): v is string => typeof v === "string"))
      : new Set();
  } catch {
    return new Set();
  }
}

export function saveReadVersions(versions: Set<string>): void {
  try {
    localStorage.setItem(READ_VERSIONS_KEY, JSON.stringify([...versions]));
  } catch {
    // Ignore storage failures.
  }
}

function compareVersions(a: string, b: string): number {
  const pa = a.split(".").map((n) => Number.parseInt(n, 10) || 0);
  const pb = b.split(".").map((n) => Number.parseInt(n, 10) || 0);
  const len = Math.max(pa.length, pb.length);
  for (let i = 0; i < len; i++) {
    const diff = (pa[i] ?? 0) - (pb[i] ?? 0);
    if (diff !== 0) return diff;
  }
  return 0;
}

function getLocalRelease(): ChangelogRelease {
  return { version: APP_VERSION, publishedAt: cachedLocalPublishedAt, entries: updateChangelog };
}

export function formatReleaseDate(iso?: string): string {
  if (!iso) return "";
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return "";
  const locale = getLanguage() === "ru" ? "ru-RU" : "en-US";
  return new Intl.DateTimeFormat(locale, {
    day: "numeric",
    month: "short",
    year: "numeric",
    hour: "2-digit",
    minute: "2-digit",
  })
    .format(date)
    .replace(/\s*г\.,?/, "");
}

function parseReleaseBody(
  body: string,
  fallbackTitle: string,
): { screenshotUrl?: string; entry: UpdateChangelog } {
  let screenshotUrl: string | undefined;
  let title = fallbackTitle;
  let activeSection: keyof Omit<UpdateChangelog, "title"> = "changed";
  const entry: Required<Omit<UpdateChangelog, "title">> = {
    added: [],
    changed: [],
    fixed: [],
    removed: [],
  };

  for (const rawLine of body.split(/\r?\n/)) {
    const line = rawLine.trim();
    if (!line) continue;
    const imgMatch = /^!\[[^\]]*]\((https?:\/\/[^)]+)\)$/.exec(line);
    if (imgMatch && !screenshotUrl) {
      screenshotUrl = imgMatch[1];
      continue;
    }
    if (line.startsWith("## ")) {
      title = line.slice(3).trim();
      continue;
    }
    if (line.startsWith("### ")) {
      const heading = line.slice(4).trim().toLowerCase();
      if (heading === "added") activeSection = "added";
      else if (heading === "changed") activeSection = "changed";
      else if (heading === "fixed") activeSection = "fixed";
      else if (heading === "removed") activeSection = "removed";
      continue;
    }
    if (line.startsWith("- ") || line.startsWith("* ")) {
      const text = line
        .slice(2)
        .trim()
        .replace(/\*\*([^*]+)\*\*/g, "<hl>$1</hl>");
      if (text) entry[activeSection].push(text);
    }
  }

  return { screenshotUrl, entry: { title, ...entry } };
}

function parseUpdateChangelogSource(
  source: string,
): Partial<Record<"ru" | "en", UpdateChangelog>> | null {
  const declIdx = source.search(/\bupdateChangelog\b/);
  if (declIdx === -1) return null;
  const eqIdx = source.indexOf("=", declIdx);
  if (eqIdx === -1) return null;
  const start = source.indexOf("{", eqIdx);
  if (start === -1) return null;

  let pos = start;
  const len = source.length;

  const skipWs = (): void => {
    while (pos < len) {
      const ch = source[pos];
      if (ch === " " || ch === "\t" || ch === "\n" || ch === "\r") {
        pos++;
      } else if (ch === "/" && source[pos + 1] === "/") {
        pos += 2;
        while (pos < len && source[pos] !== "\n") pos++;
      } else if (ch === "/" && source[pos + 1] === "*") {
        pos += 2;
        while (pos < len && !(source[pos] === "*" && source[pos + 1] === "/")) pos++;
        pos += 2;
      } else {
        break;
      }
    }
  };

  const readString = (): string => {
    const quote = source[pos++];
    let out = "";
    while (pos < len) {
      const ch = source[pos++];
      if (ch === quote) return out;
      if (ch === "\\") {
        const next = source[pos++];
        if (next === "n") out += "\n";
        else if (next === "r") out += "\r";
        else if (next === "t") out += "\t";
        else if (next !== undefined) out += next;
      } else {
        out += ch;
      }
    }
    return out;
  };

  const readValue = (): unknown => {
    skipWs();
    const ch = source[pos];
    if (ch === '"' || ch === "'" || ch === "`") return readString();
    if (ch === "[") {
      pos++;
      const arr: unknown[] = [];
      while (pos < len) {
        skipWs();
        if (source[pos] === "]") {
          pos++;
          return arr;
        }
        arr.push(readValue());
        skipWs();
        if (source[pos] === ",") pos++;
      }
      return arr;
    }
    if (ch === "{") {
      pos++;
      const obj: Record<string, unknown> = {};
      while (pos < len) {
        skipWs();
        if (source[pos] === "}") {
          pos++;
          return obj;
        }
        let key = "";
        if (source[pos] === '"' || source[pos] === "'") {
          key = readString();
        } else {
          const keyStart = pos;
          while (pos < len && /[\w$-]/.test(source[pos] ?? "")) pos++;
          key = source.slice(keyStart, pos);
        }
        skipWs();
        if (source[pos] !== ":") return obj;
        pos++;
        obj[key] = readValue();
        skipWs();
        if (source[pos] === ",") pos++;
      }
      return obj;
    }
    return undefined;
  };

  const parsed = readValue();
  if (!parsed || typeof parsed !== "object") return null;
  const record = parsed as Record<string, unknown>;
  const result: Partial<Record<"ru" | "en", UpdateChangelog>> = {};
  for (const lang of ["ru", "en"] as const) {
    const raw = record[lang];
    if (!raw || typeof raw !== "object") continue;
    const item = raw as Record<string, unknown>;
    const toStrings = (val: unknown): string[] | undefined =>
      Array.isArray(val) ? val.filter((x): x is string => typeof x === "string") : undefined;
    result[lang] = {
      title: typeof item.title === "string" ? item.title : undefined,
      added: toStrings(item.added),
      changed: toStrings(item.changed),
      fixed: toStrings(item.fixed),
      removed: toStrings(item.removed),
    };
  }
  return result.ru || result.en ? result : null;
}

async function fetchTagChangelog(
  rawTag: string,
  signal: AbortSignal,
): Promise<Partial<Record<"ru" | "en", UpdateChangelog>> | null> {
  try {
    const url = `${GITHUB_RAW_BASE}/${encodeURIComponent(rawTag)}/update/changelog.ts`;
    const response = await fetch(url, { signal });
    if (!response.ok) return null;
    const text = await response.text();
    return parseUpdateChangelogSource(text);
  } catch {
    return null;
  }
}

function getFallbackTagVersions(current: string): string[] {
  const parts = current.split(".").map((n) => Number.parseInt(n, 10) || 0);
  const major = parts[0] ?? 0;
  const minor = parts[1] ?? 0;
  const versions: string[] = [];
  for (let m = minor - 1; m >= 1 && versions.length < 8; m--) {
    versions.push(`${major}.${m}`);
  }
  return versions;
}

async function fetchFallbackTagReleases(signal: AbortSignal): Promise<ChangelogRelease[]> {
  const versions = getFallbackTagVersions(APP_VERSION);
  const results = await Promise.all(
    versions.map(async (version): Promise<ChangelogRelease | null> => {
      const rawTag = `v${version}`;
      const entries = await fetchTagChangelog(rawTag, signal);
      if (!entries) return null;
      return {
        version,
        screenshotUrl: `${GITHUB_RAW_BASE}/${encodeURIComponent(rawTag)}/update/image.png`,
        entries,
      };
    }),
  );
  return results
    .filter((item): item is ChangelogRelease => item !== null)
    .sort((a, b) => compareVersions(a.version, b.version));
}

async function fetchRemoteReleases(): Promise<ChangelogRelease[]> {
  if (cachedRemoteReleases) return cachedRemoteReleases;
  const diskCache = readCachedReleases();
  if (diskCache && Date.now() - diskCache.fetchedAt < RELEASES_CACHE_TTL_MS) {
    cachedLocalPublishedAt = diskCache.localPublishedAt;
    cachedRemoteReleases = diskCache.releases;
    return diskCache.releases;
  }
  if (remoteFetchPromise) return remoteFetchPromise;

  remoteFetchPromise = (async () => {
    const controller = new AbortController();
    const timer = window.setTimeout(() => controller.abort(), 5000);
    try {
      const response = await fetch(GITHUB_RELEASES_URL, {
        headers: { Accept: "application/vnd.github+json" },
        signal: controller.signal,
      });
      if (!response.ok) {
        if (diskCache) {
          cachedLocalPublishedAt = diskCache.localPublishedAt;
          cachedRemoteReleases = diskCache.releases;
          return diskCache.releases;
        }
        const fallback = await fetchFallbackTagReleases(controller.signal);
        if (fallback.length) {
          cachedRemoteReleases = fallback;
        }
        return fallback;
      }
      const data: unknown = await response.json();
      if (!Array.isArray(data)) return diskCache?.releases ?? [];

      const candidates: Array<{
        rawTag: string;
        version: string;
        publishedAt?: string;
        body: string;
        name: string;
      }> = [];

      for (const item of data) {
        if (!item || typeof item !== "object") continue;
        const rec = item as Record<string, unknown>;
        if (rec.draft === true || rec.prerelease === true) continue;
        const rawTag = typeof rec.tag_name === "string" ? rec.tag_name.trim() : "";
        const version = formatDisplayVersion(rawTag.replace(/^v/i, ""));
        if (!version) continue;
        const publishedAt =
          typeof rec.published_at === "string"
            ? rec.published_at
            : typeof rec.created_at === "string"
              ? rec.created_at
              : undefined;
        const cmp = compareVersions(version, APP_VERSION);
        if (cmp === 0 && publishedAt) {
          cachedLocalPublishedAt = publishedAt;
          continue;
        }
        if (cmp >= 0) continue;
        const body = typeof rec.body === "string" ? rec.body : "";
        const name =
          typeof rec.name === "string"
            ? rec.name.replace(/^v?\d[\d.]*\s*[-—:]?\s*/i, "").trim()
            : "";
        candidates.push({ rawTag, version, publishedAt, body, name });
      }

      const parsed = await Promise.all(
        candidates.map(
          async ({ rawTag, version, publishedAt, body, name }): Promise<ChangelogRelease> => {
            const { screenshotUrl: bodyScreenshot, entry } = parseReleaseBody(
              body,
              name || `v${version}`,
            );
            const tagEntries = await fetchTagChangelog(rawTag, controller.signal);
            const screenshotUrl =
              bodyScreenshot ?? `${GITHUB_RAW_BASE}/${encodeURIComponent(rawTag)}/update/image.png`;
            return {
              version,
              publishedAt,
              screenshotUrl,
              entries: tagEntries ?? { en: entry, ru: entry },
            };
          },
        ),
      );

      parsed.sort((a, b) => compareVersions(a.version, b.version));
      cachedRemoteReleases = parsed;
      writeCachedReleases(parsed, cachedLocalPublishedAt);
      return parsed;
    } catch {
      if (diskCache) {
        cachedLocalPublishedAt = diskCache.localPublishedAt;
        cachedRemoteReleases = diskCache.releases;
        return diskCache.releases;
      }
      return [];
    } finally {
      window.clearTimeout(timer);
      remoteFetchPromise = null;
    }
  })();

  return remoteFetchPromise;
}

function getReleasesSince(
  remote: ChangelogRelease[],
  lastSeen?: string | null,
): ChangelogRelease[] {
  const local = getLocalRelease();
  if (lastSeen === undefined) return [...remote, local];
  if (!lastSeen) return [local];
  const missed = remote.filter((item) => compareVersions(item.version, lastSeen) > 0);
  return [...missed, local];
}

export async function getChangelog(lastSeen?: string | null): Promise<ChangelogRelease[]> {
  if (!cachedRemoteReleases) {
    const diskCache = readCachedReleases();
    if (diskCache && Date.now() - diskCache.fetchedAt < RELEASES_CACHE_TTL_MS) {
      cachedLocalPublishedAt = diskCache.localPublishedAt;
      cachedRemoteReleases = diskCache.releases;
    }
  }
  const remote = cachedRemoteReleases ?? (await fetchRemoteReleases());
  return getReleasesSince(remote, lastSeen);
}
