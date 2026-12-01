import { updateChangelog, type UpdateChangelog } from "../../update/changelog";
import bellUrl from "../assets/icons/bell.svg?url";
import pencilUrl from "../assets/icons/pencil.svg?url";
import tagUrl from "../assets/icons/tag.svg?url";
import trashUrl from "../assets/icons/trash.svg?url";
import xUrl from "../assets/icons/x.svg?url";
import { Component } from "../core/component";
import { getLanguage, t } from "../core/i18n";
import { APP_VERSION, formatDisplayVersion } from "../core/version";
import { createModalButton, ModalDialog } from "./modal-dialog";
import "../styles/glint.css";
import "./changelog-modal.css";

interface ChangelogRelease {
  version: string;
  publishedAt?: string;
  screenshotUrl?: string;
  entries: Partial<Record<"ru" | "en", UpdateChangelog>>;
}

const GITHUB_RELEASES_URL = "https://api.github.com/repos/Disketaa/Bezdna/releases?per_page=15";
const GITHUB_RAW_BASE = "https://raw.githubusercontent.com/Disketaa/Bezdna";
const RELEASES_CACHE_KEY = "bezdna_changelog_releases_v2";
const RELEASES_CACHE_TTL_MS = 15 * 60 * 1000;
const REVEAL_EASING = "cubic-bezier(0.22, 1, 0.36, 1)";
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
      localPublishedAt: typeof parsed.localPublishedAt === "string" ? parsed.localPublishedAt : undefined,
      releases: parsed.releases,
    };
  } catch {
    return null;
  }
}

function writeCachedReleases(releases: ChangelogRelease[], localPublishedAt?: string): void {
  try {
    const payload: CachedReleasesPayload = {
      fetchedAt: Date.now(),
      localPublishedAt,
      releases,
    };
    localStorage.setItem(RELEASES_CACHE_KEY, JSON.stringify(payload));
  } catch {
    // ignore storage quota errors
  }
}

function prefersReducedMotion(): boolean {
  return window.matchMedia("(prefers-reduced-motion: reduce)").matches;
}

function animateRiseIn(
  el: HTMLElement | null | undefined,
  offsetY = 6,
  duration = 220,
  delay = 0,
): void {
  if (!el || prefersReducedMotion()) return;
  el.animate(
    [
      { opacity: 0, transform: `translateY(${offsetY}px)` },
      { opacity: 1, transform: "translateY(0)" },
    ],
    { duration, delay, easing: REVEAL_EASING, fill: "backwards" },
  );
}

function animateHeightFrom(
  el: HTMLElement | null | undefined,
  prevHeight: number,
  duration = 220,
): Animation | null {
  if (!el || prevHeight <= 0 || prefersReducedMotion()) return null;
  const nextHeight = el.getBoundingClientRect().height;
  if (Math.abs(nextHeight - prevHeight) < 2) return null;
  return el.animate(
    [{ height: `${prevHeight}px` }, { height: `${nextHeight}px` }],
    { duration, easing: REVEAL_EASING },
  );
}

export interface ChangelogSection {
  title: string;
  items: string[];
  icon?: string;
  iconRotate?: boolean;
  danger?: boolean;
}

export interface ChangelogContent {
  screenshotUrl?: string;
  screenshotTitle?: string;
  sections?: ChangelogSection[];
}

const HIGHLIGHT_RE = /<hl>([\s\S]*?)<\/hl>/g;

export function renderHighlightedText(target: HTMLElement, text: string): void {
  target.replaceChildren();
  HIGHLIGHT_RE.lastIndex = 0;
  let lastIndex = 0;
  for (const match of text.matchAll(HIGHLIGHT_RE)) {
    const start = match.index ?? 0;
    if (start > lastIndex) {
      target.appendChild(document.createTextNode(text.slice(lastIndex, start)));
    }
    const hl = document.createElement("hl");
    hl.textContent = match[1] ?? "";
    target.appendChild(hl);
    lastIndex = start + match[0].length;
  }
  if (lastIndex < text.length) {
    target.appendChild(document.createTextNode(text.slice(lastIndex)));
  }
}

const titleImages = import.meta.glob<string>("../../update/*.{png,jpg,jpeg,webp}", {
  eager: true,
  import: "default",
});
const DEFAULT_SCREENSHOT_URL = Object.values(titleImages)[0];

const READ_VERSIONS_KEY = "bezdna:read-changelog-versions";

function loadReadVersions(): Set<string> {
  try {
    const raw = localStorage.getItem(READ_VERSIONS_KEY);
    if (!raw) return new Set();
    const parsed: unknown = JSON.parse(raw);
    return Array.isArray(parsed) ? new Set(parsed.filter((v): v is string => typeof v === "string")) : new Set();
  } catch {
    return new Set();
  }
}

function saveReadVersions(versions: Set<string>): void {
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
  return {
    version: APP_VERSION,
    publishedAt: cachedLocalPublishedAt,
    screenshotUrl: DEFAULT_SCREENSHOT_URL,
    entries: updateChangelog,
  };
}

function formatReleaseDate(iso?: string): string {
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

function parseReleaseBody(body: string, fallbackTitle: string): { screenshotUrl?: string; entry: UpdateChangelog } {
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
      const text = line.slice(2).trim().replace(/\*\*([^*]+)\*\*/g, "<hl>$1</hl>");
      if (text) entry[activeSection].push(text);
    }
  }

  return { screenshotUrl, entry: { title, ...entry } };
}

function parseUpdateChangelogSource(source: string): Partial<Record<"ru" | "en", UpdateChangelog>> | null {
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
        const name = typeof rec.name === "string" ? rec.name.replace(/^v?\d[\d.]*\s*[-—:]?\s*/i, "").trim() : "";
        candidates.push({ rawTag, version, publishedAt, body, name });
      }

      const parsed = await Promise.all(
        candidates.map(async ({ rawTag, version, publishedAt, body, name }): Promise<ChangelogRelease> => {
          const { screenshotUrl: bodyScreenshot, entry } = parseReleaseBody(body, name || `v${version}`);
          const tagEntries = await fetchTagChangelog(rawTag, controller.signal);
          const screenshotUrl =
            bodyScreenshot ?? `${GITHUB_RAW_BASE}/${encodeURIComponent(rawTag)}/update/image.png`;
          return {
            version,
            publishedAt,
            screenshotUrl,
            entries: tagEntries ?? { en: entry, ru: entry },
          };
        }),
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

function getReleasesSince(remote: ChangelogRelease[], lastSeen?: string | null): ChangelogRelease[] {
  const local = getLocalRelease();
  if (lastSeen === undefined) return [...remote, local];
  if (!lastSeen) return [local];
  const missed = remote.filter((item) => compareVersions(item.version, lastSeen) > 0);
  return [...missed, local];
}

function getSections(entry: UpdateChangelog): ChangelogSection[] {
  return [
    { title: t("changelogAdded"), icon: xUrl, iconRotate: true, items: entry.added ?? [] },
    { title: t("changelogChanged"), icon: pencilUrl, items: entry.changed ?? [] },
    { title: t("changelogFixed"), icon: tagUrl, items: entry.fixed ?? [] },
    { title: t("changelogRemoved"), icon: trashUrl, danger: true, items: entry.removed ?? [] },
  ];
}

export class ChangelogModal extends Component {
  static observedAttributes = ["open"];

  private dialog: ModalDialog | null = null;
  private content: ChangelogContent = {};
  private releases: ChangelogRelease[] = [getLocalRelease()];
  private releaseIndex = 0;
  private transitionDir = 0;
  private bodyAnimation: Animation | null = null;
  private loadingRemote = false;
  private readVersions = loadReadVersions();

  private readonly onKeyDown = (event: KeyboardEvent): void => {
    if (!this.hasAttribute("open") || this.releases.length <= 1) return;
    if (event.ctrlKey || event.metaKey || event.altKey) return;
    const delta =
      event.key === "ArrowLeft" || event.code === "KeyA"
        ? -1
        : event.key === "ArrowRight" || event.code === "KeyD"
          ? 1
          : 0;
    if (!delta) return;
    event.preventDefault();
    event.stopPropagation();
    const next = this.releaseIndex + delta;
    if (next < 0 || next >= this.releases.length) return;
    this.transitionDir = delta;
    this.releaseIndex = next;
    this.renderContent();
  };

  set data(value: ChangelogContent) {
    this.content = value;
    if (this.isConnected) {
      this.renderContent();
    }
  }

  setReleases(releases: ChangelogRelease[]): void {
    const activeVersion = this.hasAttribute("open") ? this.releases[this.releaseIndex]?.version : undefined;
    this.releases = releases.length ? releases : [getLocalRelease()];
    const keptIndex = activeVersion ? this.releases.findIndex((item) => item.version === activeVersion) : -1;
    this.releaseIndex = keptIndex >= 0 ? keptIndex : this.releases.length - 1;
    if (this.isConnected) {
      this.renderContent();
    }
  }

  setLoadingRemote(loading: boolean): void {
    if (this.loadingRemote === loading) return;
    this.loadingRemote = loading;
    if (this.isConnected) {
      this.renderContent();
    }
  }

  protected override render(): void {
    if (!this.dialog) {
      this.dialog = document.createElement("modal-dialog") as ModalDialog;
      this.dialog.addEventListener("modal-close", () => {
        this.removeAttribute("open");
        this.dispatchEvent(new CustomEvent("modal-close", { bubbles: true }));
      });
      this.appendChild(this.dialog);
      this.renderContent();
    }

    window.removeEventListener("keydown", this.onKeyDown, true);
    window.addEventListener("keydown", this.onKeyDown, true);
    this.syncOpenState();
  }

  disconnectedCallback(): void {
    window.removeEventListener("keydown", this.onKeyDown, true);
  }

  protected attributeChangedCallback(name: string): void {
    if (name === "open" && this.isConnected) {
      this.syncOpenState();
    }
  }

  open(): void {
    this.setAttribute("open", "");
  }

  close(): void {
    this.removeAttribute("open");
  }

  private renderContent(): void {
    if (!this.dialog) return;

    const release = this.releases[this.releaseIndex] ?? this.releases[0];
    if (release && !this.readVersions.has(release.version)) {
      this.readVersions.add(release.version);
      saveReadVersions(this.readVersions);
    }
    const entry = release?.entries[getLanguage()] ?? release?.entries.en ?? {};
    this.dialog.setAttribute("icon", bellUrl);
    this.dialog.setAttribute("heading", entry.title || t("changelogTitle"));
    if (release) {
      this.dialog.setAttribute("badge", formatDisplayVersion(release.version));
      const dateLabel = formatReleaseDate(release.publishedAt);
      if (dateLabel) {
        this.dialog.setAttribute("badge-meta", `• ${dateLabel}`);
      } else {
        this.dialog.removeAttribute("badge-meta");
      }
    } else {
      this.dialog.removeAttribute("badge");
      this.dialog.removeAttribute("badge-meta");
    }

    const hero = document.createElement("div");
    hero.className = "changelog-modal__hero";

    const screenshotUrl = this.content.screenshotUrl ?? release?.screenshotUrl ?? DEFAULT_SCREENSHOT_URL;
    if (screenshotUrl) {
      const img = document.createElement("img");
      img.className = "changelog-modal__hero-img";
      img.src = screenshotUrl;
      img.alt = this.content.screenshotTitle ?? t("changelogTitle");
      if (!img.complete) {
        hero.classList.add("cover-loading");
        const finishLoad = (loaded: boolean): void => {
          const prevHeroHeight = hero.isConnected ? hero.getBoundingClientRect().height : 0;
          hero.classList.remove("cover-loading");
          if (loaded) {
            animateHeightFrom(hero, prevHeroHeight, 240);
            animateRiseIn(img, 8, 240);
          }
        };
        img.addEventListener("load", () => finishLoad(true), { once: true });
        img.addEventListener("error", () => finishLoad(false), { once: true });
      }
      hero.appendChild(img);
    }

    const sectionsContainer = document.createElement("div");
    sectionsContainer.className = "changelog-modal__sections";

    for (const section of this.content.sections ?? getSections(entry)) {
      if (!section.items.length) continue;

      const sectionEl = document.createElement("section");
      sectionEl.className = "changelog-modal__section";

      const divider = document.createElement("div");
      divider.className = section.danger
        ? "section-divider section-divider--left section-divider--danger"
        : "section-divider section-divider--left";
      if (section.icon) {
        const iconEl = document.createElement("span");
        iconEl.className = section.iconRotate
          ? "changelog-modal__section-icon mask-icon changelog-modal__section-icon--plus"
          : "changelog-modal__section-icon mask-icon";
        iconEl.setAttribute("aria-hidden", "true");
        const mask = `url("${section.icon}")`;
        iconEl.style.maskImage = mask;
        iconEl.style.webkitMaskImage = mask;
        divider.appendChild(iconEl);
      }
      const titleEl = document.createElement("span");
      titleEl.className = "glint-text";
      titleEl.textContent = section.title;
      titleEl.dataset.text = section.title;
      titleEl.style.setProperty("--glint-index", String(sectionsContainer.childElementCount));
      divider.appendChild(titleEl);

      const list = document.createElement("ol");
      list.className = "changelog-modal__list";
      for (const itemText of section.items) {
        const li = document.createElement("li");
        li.className = "changelog-modal__item";
        const textEl = document.createElement("span");
        renderHighlightedText(textEl, itemText);
        li.appendChild(textEl);
        list.appendChild(li);
      }

      sectionEl.append(divider, list);
      sectionsContainer.appendChild(sectionEl);
    }

    const closeBtn = createModalButton({
      label: t("close"),
      variant: "primary",
      shortcut: "Esc | Enter | Space",
      onClick: () => this.close(),
    });

    const page = document.createElement("div");
    page.className = "changelog-modal__page";
    page.append(hero, sectionsContainer);
    const dir = this.transitionDir;
    this.transitionDir = 0;
    const body = this.dialog.querySelector<HTMLElement>(".modal-dialog__body");
    const prevHeight = dir !== 0 && body && !prefersReducedMotion() ? body.getBoundingClientRect().height : 0;
    this.bodyAnimation?.cancel();
    this.bodyAnimation = null;
    this.dialog.setBody(page);
    if (body) body.scrollTop = 0;
    if (!prefersReducedMotion()) {
      animateRiseIn(this.dialog.querySelector<HTMLElement>(".modal-dialog__title"), 6, 220);
      animateRiseIn(this.dialog.querySelector<HTMLElement>(".modal-dialog__meta"), 6, 220, 35);
      if (dir !== 0) {
        const anim = animateHeightFrom(body, prevHeight, 220);
        if (anim) {
          this.bodyAnimation = anim;
          anim.addEventListener("finish", () => {
            if (this.bodyAnimation === anim) this.bodyAnimation = null;
          }, { once: true });
        }
        page.animate(
          [
            { opacity: 0, transform: `translateX(${dir * 24}px)` },
            { opacity: 1, transform: "translateX(0)" },
          ],
          { duration: 220, easing: REVEAL_EASING },
        );
      }
      Array.from(sectionsContainer.children).forEach((section, index) => {
        animateRiseIn(section as HTMLElement, 8, 240, index * 35);
      });
    }
    if ((this.releases.length > 1 || this.loadingRemote) && release) {
      const nav = this.createVersionSwitcher();
      this.dialog.setFooter(nav, closeBtn);
    } else {
      this.dialog.setFooter(closeBtn);
    }
  }

  private createVersionSwitcher(): HTMLElement {
    const nav = document.createElement("div");
    nav.className = "changelog-modal__nav";

    const selectRelease = (index: number): void => {
      if (index < 0 || index >= this.releases.length || index === this.releaseIndex) return;
      this.transitionDir = index > this.releaseIndex ? 1 : -1;
      this.releaseIndex = index;
      this.renderContent();
    };

    const createStep = (
      delta: number,
      label: string,
      shortcut: string,
      path: string,
      disabled: boolean,
    ): HTMLButtonElement => {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "modal-dialog__btn changelog-modal__nav-btn";
      btn.disabled = disabled;
      btn.setAttribute("aria-label", label);
      btn.dataset.tooltip = label;
      btn.dataset.shortcut = shortcut;
      btn.innerHTML = `<svg viewBox="0 0 16 16" fill="none" aria-hidden="true"><path d="${path}" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" /></svg>`;
      btn.addEventListener("click", () => selectRelease(this.releaseIndex + delta));
      return btn;
    };

    const prevBtn = createStep(-1, t("previousVersion"), "A | \u2190", "M10 4L6 8L10 12", this.releaseIndex <= 0);
    const nextBtn = createStep(
      1,
      t("nextVersion"),
      "D | \u2192",
      "M6 4L10 8L6 12",
      this.releaseIndex >= this.releases.length - 1,
    );

    const maxVisible = 3;
    const windowStart = Math.max(0, Math.min(this.releaseIndex - 1, this.releases.length - maxVisible));
    const visible = this.releases.slice(windowStart, windowStart + maxVisible);

    nav.append(prevBtn);
    if (this.loadingRemote && this.releases.length <= 1) {
      for (let i = 0; i < 2; i++) {
        const skeleton = document.createElement("span");
        skeleton.className = "modal-dialog__btn changelog-modal__version-btn changelog-modal__version-skeleton cover-loading";
        skeleton.setAttribute("aria-hidden", "true");
        skeleton.textContent = "\u00a0";
        nav.append(skeleton);
      }
    }
    visible.forEach((item, offset) => {
      const idx = windowStart + offset;
      const btn = document.createElement("button");
      btn.type = "button";
      const isSelected = idx === this.releaseIndex;
      const isUnread = !this.readVersions.has(item.version);
      if (!isSelected) btn.dataset.tooltip = t("openVersion");
      else btn.setAttribute("aria-current", "true");
      btn.className = [
        "modal-dialog__btn",
        "changelog-modal__version-btn",
        isSelected ? "changelog-modal__version-btn--active" : "",
        isUnread ? "changelog-modal__version-btn--unread" : "",
      ]
        .filter(Boolean)
        .join(" ");
      if (isUnread) {
        const span = document.createElement("span");
        span.className = "glint-text";
        span.textContent = item.version;
        span.dataset.text = item.version;
        span.style.setProperty("--glint-index", String(offset));
        btn.append(span);
      } else {
        btn.textContent = item.version;
      }
      btn.addEventListener("click", () => selectRelease(idx));
      nav.append(btn);
    });
    nav.append(nextBtn);
    return nav;
  }

  private syncOpenState(): void {
    if (!this.dialog) return;
    if (this.hasAttribute("open")) {
      this.dialog.open();
      const body = this.dialog.querySelector<HTMLElement>(".modal-dialog__body");
      if (body) body.scrollTop = 0;
    } else {
      this.dialog.close();
    }
  }
}

if (!customElements.get("changelog-modal")) {
  customElements.define("changelog-modal", ChangelogModal);
}

export function openChangelogModal(lastSeen?: string | null): ChangelogModal {
  let modal = document.querySelector<ChangelogModal>("changelog-modal");
  if (!modal) {
    modal = document.createElement("changelog-modal") as ChangelogModal;
    document.body.appendChild(modal);
  }
  if (!cachedRemoteReleases) {
    const diskCache = readCachedReleases();
    if (diskCache && Date.now() - diskCache.fetchedAt < RELEASES_CACHE_TTL_MS) {
      cachedLocalPublishedAt = diskCache.localPublishedAt;
      cachedRemoteReleases = diskCache.releases;
    }
  }
  modal.setReleases(getReleasesSince(cachedRemoteReleases ?? [], lastSeen));
  modal.setLoadingRemote(!cachedRemoteReleases);
  modal.open();
  if (!cachedRemoteReleases) {
    void fetchRemoteReleases().then((remote) => {
      modal?.setLoadingRemote(false);
      if (remote.length && modal?.hasAttribute("open")) {
        modal.setReleases(getReleasesSince(remote, lastSeen));
      }
    });
  }
  return modal;
}
