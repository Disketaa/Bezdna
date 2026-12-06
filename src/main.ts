import "@fontsource/inter/latin-400.css";
import "@fontsource/inter/latin-500.css";
import "@fontsource/inter/latin-600.css";
import "@fontsource/inter/latin-700.css";
import "@fontsource/inter/cyrillic-400.css";
import "@fontsource/inter/cyrillic-500.css";
import "@fontsource/inter/cyrillic-600.css";
import "@fontsource/inter/cyrillic-700.css";
import globeUrl from "./assets/icons/globe.svg?url";
import signalUrl from "./assets/icons/signal.svg?url";
import settingsUrl from "./assets/icons/settings.svg?url";
import "./styles/base.css";
import "./core/tooltip";
import { t } from "./core/i18n";
import { isHistoryNavigation, SKIP_SETTLE_MS, stepQueuedSkip } from "./core/queue-navigation";
import {
  PlaybackQueueExecutor,
  DiveEmptyResult,
  DivePendingRetry,
  DiveCompensationError,
  type PlaybackEntry,
  type PlaybackState,
  insertEntriesAfterCurrent,
  moveEntryBefore,
  removeEntry,
  replaceQueue,
  restoreInitialQueue,
  canPrepareDive,
  preservesNavigationIndices,
  selectEntry,
  shuffleUpcomingEntries,
} from "./core/playback-queue";
import { stepScroll } from "./core/scroll-fade";
import { recordPlaybackTiming } from "./components/dev-queue-log";
import { animatePageTransition } from "./core/page-transition";
import "./styles/reveal-outline.css";
import "./views/layout.css";
import "./components/album-cover";
import type { AlbumCover } from "./components/album-cover";
import "./components/album-metadata";
import type { AlbumMetadata } from "./components/album-metadata";
import "./components/dive";
import type { Dive } from "./components/dive";
import "./components/playback-dock";
import "./components/transport-controls";
import "./components/track-progress";
import "./components/volume-control";
import "./components/now-playing";
import type { NowPlaying } from "./components/now-playing";
import type { TransportControls } from "./components/transport-controls";
import type { VolumeControl } from "./components/volume-control";
import type { TrackProgress } from "./components/track-progress";
import { animatePress } from "./core/press";
import "./components/gradient-canvas";
import type { GradientCanvas } from "./components/gradient-canvas";
import "./components/window-titlebar";
import { checkForUpdates } from "./core/updater";
import { APP_VERSION } from "./core/version";
import { openChangelogModal } from "./components/changelog-modal";
import { openYandexModal } from "./components/yandex-modal";
import "./views/search-view";
import type { SearchView } from "./views/search-view";
import type { SearchInput } from "./components/search-input";
import { getAppearanceSettings, type AppearanceSettings } from "./core/appearance-settings";
import "./views/explore-view";
import type { ExploreView } from "./views/explore-view";
import "./views/settings-view";
import type { SettingsView } from "./views/settings-view";
import { applyAccentColor, getAverageColor, type CoverPalette } from "./core/averagecolor";
import { initRevealOutline } from "./core/reveal";
import { isVisualVisible, watchVisualVisibility } from "./core/visual-visibility";
import {
  createObjectUrlFromBytes,
  fetchCoverBytes,
  getCachedAvatarUrl,
  rememberTrackAccentHex,
} from "./core/cover";
import {
  onPlayerPeaks,
  onPlayerState,
  onRadioUpdated,
  onPlaybackQueueUpdated,
  onDiveRecovered,
  player,
  windowControls,
  type FeedbackType,
  type PlaybackStatus,
  type PlayerState,
  type RadioMode,
  type RadioQueueSnapshot,
  type RadioTrackItem,
  type Track,
} from "./core/ipc";

const SESSION_KEY = "bezdna:session";
type TabId = "explore" | "dive" | "settings";

interface SavedSession {
  track: Track | null;
  queue: Track[];
  queueIndex: number;
  history: number[];
  positionMs: number;
  repeat: boolean;
  activeTab: TabId;
  volume: number;
  muted: boolean;
}

function loadSavedSession(): SavedSession | null {
  try {
    const raw = localStorage.getItem(SESSION_KEY);
    if (!raw) return null;
    const parsed = JSON.parse(raw) as Partial<SavedSession>;
    if (!parsed || typeof parsed !== "object") return null;
    const tab: TabId =
      parsed.activeTab === "explore" ||
      parsed.activeTab === "dive" ||
      parsed.activeTab === "settings"
        ? parsed.activeTab
        : "dive";
    return {
      track: parsed.track && typeof parsed.track.id === "string" ? parsed.track : null,
      queue: Array.isArray(parsed.queue) ? parsed.queue : [],
      queueIndex: typeof parsed.queueIndex === "number" ? parsed.queueIndex : -1,
      history: Array.isArray(parsed.history)
        ? parsed.history.filter(
            (n): n is number => typeof n === "number" && Number.isInteger(n) && n >= 0,
          )
        : [],
      positionMs:
        typeof parsed.positionMs === "number" && Number.isFinite(parsed.positionMs)
          ? Math.max(0, parsed.positionMs)
          : 0,
      repeat: Boolean(parsed.repeat),
      activeTab: tab,
      volume:
        typeof parsed.volume === "number" && Number.isFinite(parsed.volume)
          ? Math.max(0, Math.min(1, parsed.volume))
          : 0.7,
      muted: Boolean(parsed.muted),
    };
  } catch {
    return null;
  }
}

const DIVE_DEBUG_ENABLED = false;

type PlaybackTransition = {
  origin: "next" | "previous" | "queue" | "manual" | "direct" | "dive";
  inputAt: number;
  recommendationWaitMs?: number;
  transactionAt?: number;
  transactionDoneAt?: number;
};

function playbackLatencyEnabled(): boolean {
  try {
    return localStorage.getItem("bezdna:playback-latency") === "1";
  } catch {
    return false;
  }
}

const diveDebug = (event: string, details: Record<string, unknown> = {}): void => {
  if (!DIVE_DEBUG_ENABLED) return;
  let payload: string;
  try {
    payload = JSON.stringify(details, null, 2);
  } catch {
    payload = String(details);
  }
  console.log(`[dive-debug +${performance.now().toFixed(1)}ms] ${event}\n${payload}`);
};

const app = document.querySelector<HTMLDivElement>("#app");
if (app) {
  const tracePlaybackTransitions = playbackLatencyEnabled();
  const saved = loadSavedSession();
  const gradientCanvas = document.createElement("gradient-canvas") as GradientCanvas;
  const layout = document.createElement("div");
  layout.className = "layout";

  const main = document.createElement("div");
  main.className = "main";
  const searchView = document.createElement("search-view") as SearchView;
  const settingsSearch = document.createElement("div");
  settingsSearch.className = "settings-search";
  settingsSearch.hidden = true;
  const settingsSearchBox = document.createElement("div");
  settingsSearchBox.className = "search-view";
  const settingsSearchInput = document.createElement("search-input") as SearchInput;
  settingsSearchInput.setAttribute("settings", "");
  settingsSearchBox.appendChild(settingsSearchInput);
  settingsSearch.appendChild(settingsSearchBox);
  const exploreView = document.createElement("explore-view") as ExploreView;
  const settingsView = document.createElement("settings-view") as SettingsView;

  const cover = document.createElement("album-cover") as AlbumCover;
  cover.setAttribute("alt", "");
  const meta = document.createElement("album-metadata") as AlbumMetadata;
  const dive = document.createElement("dive-block") as Dive;
  dive.setAttribute("data-empty", "");
  const row = document.createElement("div");
  row.className = "dive__row";
  row.append(cover);
  dive.append(row, meta);
  main.append(exploreView, dive, settingsView);

  let activeTab: TabId = saved?.activeTab ?? "dive";
  const queueExecutor = new PlaybackQueueExecutor({
    get: () => player.playbackQueueGet(),
    replace: (expected, replacement) => player.playbackQueueReplace(expected, replacement),
  });
  let playbackState: PlaybackState = {
    revision: 0,
    entries: [],
    current_index: null,
    exclusions: [],
  };
  let playbackQueueUncertain = false;
  let currentTrack: Track | null = saved?.track ?? null;
  let queue: Track[] = [];
  let queueIndex = -1;
  let historyIds: string[] = [];
  const forwardHistory = new Set<string>();
  let pendingNavigationId: string | null = null;
  let navigationSequence = 0;
  const makeEntry = (
    track: Track,
    origin: "manual" | "dive" = "manual",
    id: string = crypto.randomUUID(),
  ): PlaybackEntry => ({ id, origin, track });
  const entryIdAt = (index: number): string | null => playbackState.entries[index]?.id ?? null;
  const indexForEntryId = (id: string | null): number =>
    id ? playbackState.entries.findIndex((entry) => entry.id === id) : -1;
  const computeHistoryIndices = (): number[] =>
    historyIds.map((id) => indexForEntryId(id)).filter((idx) => idx >= 0);
  const setHistoryFromIndices = (indices: number[]): void => {
    historyIds = indices.map((idx) => entryIdAt(idx)).filter((id): id is string => id !== null);
  };
  const applyConfirmedState = (state: PlaybackState): void => {
    if (state.revision < playbackState.revision) return;
    for (const entry of state.entries) {
      if (entry.origin === "dive") {
        entry.track.dive_generated = true;
        entry.track.dive_entry_id = entry.id;
      }
    }
    const previous = {
      currentIndex: queueIndex,
      queueLength: queue.length,
      revision: playbackState.revision,
      currentTitle: currentTrack?.title ?? null,
    };
    playbackState = state;
    queue = state.entries.map((entry) => entry.track);
    queueIndex = state.current_index ?? -1;
    const validIds = new Set(state.entries.map((entry) => entry.id));
    historyIds = historyIds.filter((id) => validIds.has(id));
    for (const id of forwardHistory) if (!validIds.has(id)) forwardHistory.delete(id);
    if (historyIds.length > 100) historyIds = historyIds.slice(-100);
    diveDebug("applyConfirmedState", {
      previous,
      next: {
        currentIndex: queueIndex,
        queueLength: queue.length,
        revision: state.revision,
        currentTitle: queue[queueIndex]?.title ?? null,
      },
      managedDivePreload,
      entries: state.entries.map((entry) => ({
        id: entry.id,
        origin: entry.origin,
        title: entry.track.title,
        diveEntryId: entry.track.dive_entry_id ?? null,
      })),
    });
  };
  let repeat = saved?.repeat ?? false;
  let currentVolume = saved?.volume ?? 0.7;
  let currentMuted = saved?.muted ?? false;
  let lastPositionMs = saved?.positionMs ?? 0;
  let lastSavedPositionMs = lastPositionMs;
  let lastStatus: PlaybackStatus = "idle";
  let isPlaying = false;
  let diveEnabled = false;
  const GENRE_ENRICHMENT_DEBOUNCE_MS = 1500;
  const DIVE_PRELOAD_GENRE_WAIT_MS = 3000;
  let diveRequest = 0;
  let diveTrackPending = false;
  let diveTrackAutoplay = false;
  let managedDivePreload: string | null = null;
  const MAX_DIVE_CONTEXT_RETRIES = 2;
  let diveContextRetries = 0;
  let diveContextRetryKey = "";
  const diveEmptyResult = new DiveEmptyResult();
  const divePendingRetry = new DivePendingRetry();
  const invalidateDivePending = (clearLoading = false): void => {
    diveRequest += 1;
    diveTrackPending = false;
    diveContextRetries = 0;
    diveContextRetryKey = "";
    divePendingRetry.take();
    if (clearLoading) dive.setDiveLoading(false);
  };
  let diveSeedReady: Promise<boolean> = Promise.resolve(true);
  let currentPlaybackId: string | null = null;
  let currentPlaybackEntryId: string | null = null;
  let playbackFeedback = Promise.resolve();
  let prefetchedForIndex = -1;
  let prefetchedTarget = "";
  let prefetchRetriedTarget = "";
  let pendingRestorePlay = Boolean(currentTrack);
  let pendingRestoreSeekMs: number | null = null;
  let skipTimer = 0;
  let pendingSkip: { index: number; history: number[]; seekToStart: boolean } | null = null;
  const renderDiveQueue = (index: number): void => {
    let previousIndex = index - 1;
    while (previousIndex >= 0 && queue[previousIndex]?.playable === false) previousIndex -= 1;
    dive.setQueue(
      queue,
      index,
      previousIndex,
      playbackState.entries.map((entry) => (entry.origin === "dive" ? entry.id : null)),
    );
    const single = queue.length === 1 && !!currentTrack;
    (transport as TransportControls).setNavigationAvailable(
      single || previousIndex >= 0,
      diveEnabled || single || queue.some((track, i) => i > index && track.playable !== false),
    );
  };
  const cancelQueuedSkip = (): void => {
    if (skipTimer) window.clearTimeout(skipTimer);
    skipTimer = 0;
    if (pendingSkip) {
      renderDiveQueue(queueIndex);
      dive.setPosition(lastPositionMs);
    }
    pendingSkip = null;
  };
  let isRadioQueue = false;
  let radioSnapshot: RadioQueueSnapshot | null = null;
  let actualListenedMs = 0;
  let playTickWallMs: number | null = null;
  let currentTrackFailed = false;
  let consecutiveRadioSkips = 0;
  const MAX_CONSECUTIVE_RADIO_SKIPS = 5;

  const saveSession = (): void => {
    try {
      lastSavedPositionMs = lastPositionMs;
      const payload: SavedSession = {
        track: currentTrack,
        queue,
        queueIndex,
        history: computeHistoryIndices().slice(-100),
        positionMs: lastPositionMs,
        repeat,
        activeTab,
        volume: currentVolume,
        muted: currentMuted,
      };
      localStorage.setItem(SESSION_KEY, JSON.stringify(payload));
    } catch {
      // Ignore storage quota/availability failures
    }
  };

  const syncDiveQueue = (): void => {
    cancelQueuedSkip();
    renderDiveQueue(queueIndex);
  };

  const sidebar = document.createElement("nav");
  sidebar.className = "sidebar";
  const primaryTabs: Array<{ id: TabId; label: string; icon?: string; disabled?: boolean }> = [
    { id: "dive", label: t("dive"), icon: signalUrl },
    { id: "explore", label: t("explore"), icon: globeUrl, disabled: true },
  ];
  const tabButtons = new Map<TabId, HTMLButtonElement>();
  let previousTab: TabId | null = null;
  const nowPlaying = document.createElement("now-playing") as NowPlaying;
  const setTab = (nextId: TabId): void => {
    const resolvedId: TabId = nextId === "explore" ? "dive" : nextId;
    const changed = resolvedId !== activeTab;
    const direction = resolvedId === "settings" ? 1 : -1;
    if (resolvedId !== activeTab) {
      previousTab = activeTab;
    }
    activeTab = resolvedId;
    nowPlaying.toggleAttribute("dive-active", resolvedId === "dive");
    exploreView.hidden = true;
    dive.setQueueOnly(resolvedId !== "dive");
    settingsView.hidden = resolvedId !== "settings";
    searchView.hidden = resolvedId === "settings";
    settingsSearch.hidden = resolvedId !== "settings";
    if (searchView.hidden) searchView.closeSearch();
    if (settingsSearch.hidden) settingsSearchInput.blur();
    if (changed) animatePageTransition(resolvedId === "settings" ? settingsView : dive, direction);
    for (const [id, btn] of tabButtons) {
      btn.classList.toggle("sidebar__item--active", id === resolvedId);
    }
    if (resolvedId === "settings") {
      void settingsView.refresh();
    }
    saveSession();
  };
  const toggleTab = (targetId: TabId): void => {
    if (activeTab === targetId && previousTab && previousTab !== activeTab) {
      setTab(previousTab);
    } else {
      setTab(targetId);
    }
  };

  primaryTabs.forEach((tab, index) => {
    const button = document.createElement("button");
    button.className = tab.disabled ? "sidebar__item" : "sidebar__item reveal-outline";
    if (tab.id === "dive") button.classList.add("glint-rainbow");
    button.type = "button";
    if (tab.disabled) {
      button.disabled = true;
    } else if (index < 9) {
      button.dataset.tooltip = t("open");
      button.dataset.shortcut = String(index + 1);
    }
    if (tab.icon) {
      const iconEl = document.createElement("span");
      iconEl.className = "sidebar__icon";
      iconEl.setAttribute("aria-hidden", "true");
      iconEl.style.maskImage = `url("${tab.icon}")`;
      iconEl.style.webkitMaskImage = `url("${tab.icon}")`;
      if (tab.id === "dive") {
        const iconWrap = document.createElement("span");
        iconWrap.className = "sidebar__icon-glow";
        iconWrap.appendChild(iconEl);
        button.appendChild(iconWrap);
      } else {
        button.appendChild(iconEl);
      }
    }
    if (tab.id === "dive") {
      const labelEl = document.createElement("span");
      labelEl.className = "sidebar__label glint-text";
      labelEl.dataset.text = tab.label;
      labelEl.textContent = tab.label;
      button.appendChild(labelEl);
    } else {
      button.append(document.createTextNode(tab.label));
    }
    if (!tab.disabled) {
      button.addEventListener("click", () => setTab(tab.id));
    }
    tabButtons.set(tab.id, button);
    sidebar.appendChild(button);
  });

  const settingsBtn = document.createElement("button");
  const sidebarDivider = document.createElement("div");
  sidebarDivider.className = "sidebar__divider";
  sidebarDivider.setAttribute("role", "separator");
  sidebar.appendChild(sidebarDivider);
  settingsBtn.className = "sidebar__item reveal-outline";
  settingsBtn.type = "button";
  settingsBtn.dataset.tooltip = t("open");
  settingsBtn.dataset.shortcut = "~";
  const settingsIcon = document.createElement("span");
  settingsIcon.className = "sidebar__icon";
  settingsIcon.setAttribute("aria-hidden", "true");
  settingsIcon.style.maskImage = `url("${settingsUrl}")`;
  settingsIcon.style.webkitMaskImage = `url("${settingsUrl}")`;
  settingsBtn.append(settingsIcon, document.createTextNode(t("settings")));
  settingsBtn.addEventListener("click", () => setTab("settings"));
  tabButtons.set("settings", settingsBtn);
  sidebar.appendChild(settingsBtn);

  setTab(activeTab);

  const dock = document.createElement("playback-dock");
  nowPlaying.addEventListener("open-dive", () => {
    setTab("dive");
  });
  const transport = document.createElement("transport-controls") as TransportControls;
  const progress = document.createElement("track-progress");
  const volume = document.createElement("volume-control");
  const dockAudioControls = document.createElement("div");
  dockAudioControls.className = "playback-dock__audio-controls";
  dockAudioControls.append(volume);
  volume.setAttribute("volume", String(currentVolume));
  volume.toggleAttribute("muted", currentMuted);
  dock.append(nowPlaying, transport, progress, dockAudioControls);

  const titlebar = document.createElement("window-titlebar");
  layout.append(sidebar, main);
  app.replaceChildren(gradientCanvas, titlebar, layout, searchView, settingsSearch, dock);
  let currentPalette: CoverPalette | null = null;
  let adaptiveColorEnabled = true;
  const applyAppearance = (settings: AppearanceSettings): void => {
    const adaptive = settings.adaptiveColor;
    if (adaptive !== adaptiveColorEnabled) {
      adaptiveColorEnabled = adaptive;
      applyAccentColor(adaptive ? currentPalette : null);
      gradientCanvas.setPalette(adaptive ? currentPalette : null);
    }
    const blurEnabled = settings.blur;
    document.documentElement.toggleAttribute("data-no-blur", !blurEnabled);
    document.documentElement.toggleAttribute("data-no-reveal", !settings.flashlight);
    document.documentElement.toggleAttribute("data-no-glint", !settings.glint);
    document.documentElement.toggleAttribute("data-no-tooltips", !settings.tooltips);
    cover.setBlurEnabled(blurEnabled);
    cover.setAppearance(settings.coverFlash, settings.vinylSpin);
    dive.setFlashEnabled(settings.coverFlash);
    searchView.setFlashEnabled(settings.coverFlash);
    transport.setFlashEnabled(settings.coverFlash);
    gradientCanvas.setFlashEnabled(settings.backgroundFlash);
    gradientCanvas.setGradientEnabled(settings.backgroundGradient);
    transport.setSpectrumEnabled(settings.pauseSpectrum);
  };
  applyAppearance(getAppearanceSettings());
  settingsView.addEventListener("appearance-changed", (event) =>
    applyAppearance((event as CustomEvent<AppearanceSettings>).detail),
  );
  settingsSearchInput.addEventListener("search-input-changed", () =>
    settingsView.searchSettings(settingsSearchInput.getValue()),
  );
  settingsSearchInput.addEventListener("search", (event) =>
    settingsView.searchSettings((event as CustomEvent<{ query: string }>).detail.query),
  );
  settingsSearchInput.addEventListener("keydown", (event) => {
    if (event.key === "Escape") {
      event.preventDefault();
      settingsSearchInput.clear();
      settingsSearchInput.blur();
    }
  });
  transport.querySelector(".transport-repeat")?.toggleAttribute("toggled", repeat);

  let coverRequestId = 0;
  let coverObjectUrl: string | null = null;
  let genreTimer: number | null = null;

  const resetTheme = (): void => {
    currentPalette = null;
    applyAccentColor(null);
    gradientCanvas.setPalette(null);
  };

  const syncWindowTitle = (track: Track | null): void => {
    const title = track
      ? track.artist
        ? `${track.artist} — ${track.title}`
        : track.title
      : "Bezdna";
    void windowControls.setTitle(title).catch(() => {});
  };

  const clearNowPlaying = (): void => {
    syncWindowTitle(null);
    dive.setAttribute("data-empty", "");
    if (genreTimer !== null) window.clearTimeout(genreTimer);
    genreTimer = null;
    ++coverRequestId;
    meta.setAttribute("track-title", t("noTrack"));
    meta.setAttribute("author", t("findTrack"));
    meta.removeAttribute("year");
    meta.removeAttribute("tracks");
    cover.removeAttribute("src");
    cover.removeAttribute("cover-loading");
    cover.setAttribute("alt", "");
    cover.setAttribute("genre", "");
    cover.removeAttribute("year");
    cover.setAttribute("playing", "false");
    nowPlaying.removeAttribute("track-title");
    nowPlaying.removeAttribute("artist");
    nowPlaying.removeAttribute("cover");
    nowPlaying.removeAttribute("cover-loading");
    nowPlaying.removeAttribute("avatar");
    nowPlaying.setLiked(false);
    nowPlaying.setDisliked(false);
    progress.setAttribute("position", "0");
    progress.setAttribute("duration", "0");
    progress.toggleAttribute("loading", false);
    transport.toggleAttribute("playing", false);
    transport.toggleAttribute("error", false);
    transport.removeAttribute("error-message");
    searchView.setActiveTrackId(null);
    searchView.setPlaybackState(null, false);
    exploreView.setCurrentTrackFeedbackVisible(false);
    resetTheme();
  };

  const explicitStateOverride = new Map<string, "liked" | "disliked" | "none">();

  const currentRadioItem = (): RadioTrackItem | null => {
    if (!isRadioQueue || !radioSnapshot || queueIndex < 0) return null;
    return radioSnapshot.items[queueIndex] ?? null;
  };

  const flushListeningTime = (): void => {
    if (playTickWallMs !== null) {
      actualListenedMs += Math.max(0, performance.now() - playTickWallMs);
      playTickWallMs = null;
    }
  };

  const submitCurrentListen = (wasIntentionalSkip: boolean, isTechnicalFailure: boolean): void => {
    flushListeningTime();
    if (!currentTrack || (actualListenedMs < 500 && loggedPlaySeq !== activePlaySeq)) {
      actualListenedMs = 0;
      return;
    }
    const rItem = currentRadioItem();
    const listened = Math.round(actualListenedMs);
    const playbackId = currentPlaybackId;
    actualListenedMs = 0;
    const payload = {
      track: currentTrack,
      playbackId,
      trackId: currentTrack.id,
      artist: currentTrack.artist,
      title: currentTrack.title,
      recordingMbid: currentTrack.recording_mbid ?? rItem?.recording_mbid ?? null,
      artistMbid: rItem?.artist_mbid ?? null,
      tags: [
        ...new Set([
          ...(currentTrack.genres ?? []),
          ...(currentTrack.tags ?? []),
          ...(rItem?.tags ?? []),
        ]),
      ],
      actualListenedMs: listened,
      durationMs: currentTrack.duration_ms,
      wasIntentionalSkip,
      isTechnicalFailure,
      radioMode: currentTrack.dive_generated
        ? "dive"
        : rItem
          ? radioSnapshot?.mode.mode
          : undefined,
      discoveryTier: rItem?.discovery_tier,
      popularityTier: rItem?.popularity_tier ?? null,
      wasDiscovery: rItem?.was_unheard ?? false,
    };
    playbackFeedback = playbackFeedback
      .then(() => player.recordListen(payload))
      .catch((error) => console.error("listening event failed", error));
  };

  const setNowPlaying = (track: Track): void => {
    syncWindowTitle(track);
    dive.removeAttribute("data-empty");
    nowPlaying.setAttribute("track-title", track.title);
    nowPlaying.setAttribute("artist", track.artist);
    nowPlaying.setLiked(false);
    nowPlaying.setDisliked(false);
    meta.setAttribute("track-title", track.title);
    meta.setAttribute("author", track.artist);
    const initialGenre = track.genres?.find((genre) => genre.trim()) || t("music");
    const requestId = ++coverRequestId;
    const isCurrentGenreRequest = (): boolean =>
      requestId === coverRequestId && currentTrack === track;
    cover.setAttribute("genre", "");
    if (track.release_year) cover.setAttribute("year", String(track.release_year));
    else cover.removeAttribute("year");
    const hasListenBrainzToken = player
      .getRecommendationSettings()
      .then((settings) => settings.has_optional_token)
      .catch(() => false);
    void hasListenBrainzToken.then((hasToken) => {
      if (!hasToken && isCurrentGenreRequest()) cover.setAttribute("genre", initialGenre);
    });
    meta.removeAttribute("year");
    meta.removeAttribute("tracks");
    exploreView.setCurrentTrackFeedbackVisible(true);
    void player
      .getTrackExplicitState(track.artist, track.title)
      .then((st) => {
        if (currentTrack?.id === track.id) {
          const state =
            explicitStateOverride.get(track.id) ??
            (st === "liked" || st === "disliked" ? st : "none");
          nowPlaying.setLiked(state === "liked");
          nowPlaying.setDisliked(state === "disliked");
        }
      })
      .catch(() => {});

    const rItem = currentRadioItem();
    if (genreTimer !== null) window.clearTimeout(genreTimer);
    genreTimer = window.setTimeout(
      () => {
        genreTimer = null;
        if (requestId !== coverRequestId) return;
        const requestTrackId = track.id;
        const requestPlaybackId = currentPlaybackId;
        let genreResolved = false;
        void diveSeedReady
          .then((ready) => (ready ? player.diveAnchorRevision() : undefined))
          .catch(() => undefined)
          .then((revision) => {
            if (!isCurrentGenreRequest()) return null;
            return hasListenBrainzToken.then((hasToken) => {
              if (!hasToken || !isCurrentGenreRequest()) return null;
              return player.enrichTrackGenre({
                artist: track.artist,
                title: track.title,
                durationMs: track.duration_ms,
                genreSource: track.genre_source ?? null,
                genres: track.genres ?? [],
                tags: track.tags ?? rItem?.tags ?? [],
                recordingMbid: track.recording_mbid ?? rItem?.recording_mbid ?? null,
                trackId: requestTrackId,
                playbackId: requestPlaybackId,
                revision,
              });
            });
          })
          .then(async (resolved) => {
            if (!resolved || !isCurrentGenreRequest()) return;
            /* The backend applies the result to the Dive context only when the
          anchor revision and playback still match. Here we only refresh the
          local track used for display and future listening events. */
            const usableGenres = resolved.genres.filter((genre) => genre.trim());
            if (usableGenres.length > 0) {
              track.genres = usableGenres;
              if (resolved.source !== track.genre_source) {
                track.genre_source_level = undefined;
                track.genre_confidence = resolved.confidence ?? undefined;
              }
              track.genre_source = resolved.source;
            }
            if (resolved.tags.length > 0 && (!track.tags || track.tags.length === 0)) {
              track.tags = resolved.tags;
            }
            if (resolved.recording_mbid && !track.recording_mbid) {
              track.recording_mbid = resolved.recording_mbid;
            }
            if (isCurrentGenreRequest()) {
              const hasToken = await hasListenBrainzToken;
              if (!isCurrentGenreRequest()) return;
              if (hasToken) {
                cover.setAttribute("genre", usableGenres[0] || initialGenre);
              }
              genreResolved = true;
              diveDebug("setNowPlaying:genre-refresh", {
                trackId: track.id,
                title: track.title,
                diveGenerated: Boolean(track.dive_generated),
                previousGenres: track.genres,
                resolvedGenres: resolved.genres,
                diveApply: resolved.dive_apply,
                usableGenres,
                requestPlaybackId,
                currentPlaybackId,
                managedDivePreload,
                diveTrackPending,
              });
            }
          })
          .catch(() => {
            if (!genreResolved && isCurrentGenreRequest())
              cover.setAttribute("genre", initialGenre);
          });
      },
      track.dive_generated ? 0 : GENRE_ENRICHMENT_DEBOUNCE_MS,
    );
    nowPlaying.removeAttribute("cover");
    nowPlaying.removeAttribute("avatar");
    cover.setAttribute("alt", track.title);

    if (track.avatar_url || track.artist_id) {
      void getCachedAvatarUrl(track).then((objectUrl) => {
        if (requestId !== coverRequestId || !objectUrl) return;
        nowPlaying.setAttribute("avatar", objectUrl);
      });
    }

    const coverUrl = track.thumbnail_url ?? "";
    if (!coverUrl) {
      nowPlaying.removeAttribute("cover-loading");
      cover.removeAttribute("cover-loading");
      cover.removeAttribute("src");
      resetTheme();
      return;
    }

    nowPlaying.toggleAttribute("cover-loading", true);
    cover.toggleAttribute("cover-loading", true);

    void fetchCoverBytes(track, "large")
      .then(async (bytes) => {
        if (requestId !== coverRequestId) return;
        const objectUrl = createObjectUrlFromBytes(bytes);
        const previousCoverUrl = coverObjectUrl;
        coverObjectUrl = objectUrl;
        nowPlaying.removeAttribute("cover-loading");
        cover.removeAttribute("cover-loading");
        nowPlaying.setAttribute("cover", objectUrl);
        cover.setAttribute("src", objectUrl);
        if (previousCoverUrl && previousCoverUrl !== objectUrl) {
          window.setTimeout(() => {
            if (coverObjectUrl !== previousCoverUrl) {
              URL.revokeObjectURL(previousCoverUrl);
            }
          }, 800);
        }

        try {
          const palette = await getAverageColor(objectUrl);
          if (requestId !== coverRequestId) return;
          rememberTrackAccentHex(track.id, palette.accentHex);
          currentPalette = palette;
          if (adaptiveColorEnabled) {
            applyAccentColor(palette);
            gradientCanvas.setPalette(palette);
          }
        } catch (error) {
          if (requestId === coverRequestId) {
            console.warn("cover color extraction failed", error);
            resetTheme();
          }
        }
      })
      .catch((error) => {
        if (requestId === coverRequestId) {
          console.warn("cover load failed", error);
          nowPlaying.removeAttribute("cover-loading");
          cover.removeAttribute("cover-loading");
          resetTheme();
        }
      });
  };

  const prefetchNext = (): void => {
    if (queue.length <= 1 || queueIndex < 0) return;
    const candidateIndex = repeat ? queueIndex : nextIndex(false);
    const candidate = queue[candidateIndex];
    if (!candidate) return;
    const candidateEntryId = entryIdAt(candidateIndex);
    const currentEntryId = entryIdAt(queueIndex);
    if (!candidateEntryId || !currentEntryId) return;
    const target = `${candidateEntryId}:${candidate.id}`;
    if (prefetchedForIndex === queueIndex && prefetchedTarget === target) return;
    if (candidate.playable === false) {
      if (isRadioQueue) {
        void player
          .radioSkipUnavailable(candidate.id)
          .then((snap) => applyRadioSnapshot(snap, false))
          .catch(() => {});
      }
      return;
    }
    prefetchedForIndex = queueIndex;
    prefetchedTarget = target;
    void fetchCoverBytes(candidate).catch(() => {});
    const requestedIndex = queueIndex;
    void player
      .prefetchTrack(candidate.id, candidateEntryId, currentEntryId)
      .then((status) => {
        if (prefetchedTarget !== target || prefetchedForIndex !== requestedIndex) return;
        if (status === "deferred" || status === "superseded") {
          prefetchedForIndex = -1;
          if (status === "deferred" && isPlaying && prefetchRetriedTarget !== target) {
            prefetchRetriedTarget = target;
            window.setTimeout(prefetchNext, 500);
          }
        }
      })
      .catch((error) => {
        if (prefetchedTarget !== target || prefetchedForIndex !== requestedIndex) return;
        prefetchedForIndex = -1;
        if (isRadioQueue) {
          console.warn("prefetch failed, skipping unavailable radio track", candidate.id, error);
          void player
            .radioSkipUnavailable(candidate.id)
            .then((snap) => applyRadioSnapshot(snap, false))
            .catch(() => {});
        }
      });
  };

  const skipUnavailableRadioTrack = (failedId: string, reason: string): void => {
    if (!isRadioQueue) return;
    const isNetworkError = reason.toLowerCase().includes("network failure");
    if (isNetworkError && consecutiveRadioSkips >= 2) {
      return;
    }
    if (consecutiveRadioSkips >= MAX_CONSECUTIVE_RADIO_SKIPS) {
      return;
    }
    consecutiveRadioSkips += 1;
    void player
      .radioSkipUnavailable(failedId)
      .then((snap) => {
        applyRadioSnapshot(snap, false);
        if (queue.length > 0) {
          const nextIdx = Math.min(queueIndex, queue.length - 1);
          if (nextIdx >= 0) playAtIndex(nextIdx, false);
        }
      })
      .catch(() => {});
  };

  const CROSSFADE_MS = 1000;
  const CROSSFADE_MIN_TRACK_MS = 5000;
  let crossfadeTriggeredForId: string | null = null;
  let activePlaySeq = 0;
  let loggedPlaySeq = -1;
  let activeTransition: (PlaybackTransition & { submittedAt: number }) | null = null;

  const playTrackItem = (
    track: Track,
    crossfadeMs = isPlaying && !currentTrackFailed ? CROSSFADE_MS : 0,
    initialPositionMs = 0,
    playbackEntryId?: string,
    automatic = false,
    transition: PlaybackTransition = { origin: "direct", inputAt: performance.now() },
  ): void => {
    cancelQueuedSkip();
    const playSeq = ++activePlaySeq;
    currentPlaybackId = crypto.randomUUID();
    currentPlaybackEntryId = playbackEntryId ?? null;
    pendingRestorePlay = false;
    pendingRestoreSeekMs = initialPositionMs > 0 ? initialPositionMs : null;
    currentTrack = track;
    crossfadeTriggeredForId = null;
    currentTrackFailed = false;
    actualListenedMs = 0;
    playTickWallMs = null;
    isPlaying = true;
    activeTransition = { ...transition, submittedAt: performance.now() };
    recordPlaybackTiming("dispatched", {
      play_seq: playSeq,
      playback_id: currentPlaybackId,
      playback_entry_id: currentPlaybackEntryId,
      origin: transition.origin,
      recommendation_wait_ms: transition.recommendationWaitMs ?? null,
      navigation_ms: (transition.transactionAt ?? transition.inputAt) - transition.inputAt,
      queue_ms:
        transition.transactionAt !== undefined && transition.transactionDoneAt !== undefined
          ? transition.transactionDoneAt - transition.transactionAt
          : null,
      input_to_dispatch_ms: activeTransition.submittedAt - transition.inputAt,
    });
    void player
      .playTrack(track.id, track.duration_ms, crossfadeMs, playSeq, playbackEntryId, automatic)
      .catch((error) => {
        if (playSeq !== activePlaySeq) return;
        activeTransition = null;
        recordPlaybackTiming("playback_dispatch_failed", { play_seq: playSeq });
        const reason = String(error);
        console.error("playback failed", reason);
        currentTrackFailed = true;
        isPlaying = false;
        transport.toggleAttribute("playing", false);
        searchView.setPlaybackState(track, false);
        progress.toggleAttribute("loading", false);
        transport.toggleAttribute("error", true);
        transport.setAttribute("error-message", reason);
        if (reason.includes("queue playback")) return;
        if (!reason.toLowerCase().includes("network failure")) {
          searchView.markTrackUnavailable(track.id, reason);
        }
        skipUnavailableRadioTrack(track.id, reason);
      });
    transport.toggleAttribute("playing", true);
    setNowPlaying(track);
    lastPositionMs = initialPositionMs;
    dive.setPosition(initialPositionMs);
    saveSession();
    searchView.setActiveTrackId(track.id);
    searchView.setPlaybackState(track, isPlaying, true);
    prefetchedForIndex = -1;
    progress.setAttribute("position", String(Math.round(initialPositionMs / 1000)));
    progress.setAttribute("duration", String(Math.round(track.duration_ms / 1000)));
    if (crossfadeMs <= 0) {
      progress.toggleAttribute("loading", true);
    }
    transport.toggleAttribute("error", false);
    transport.removeAttribute("error-message");
  };

  const playAtIndex = async (
    index: number,
    recordHistory = true,
    crossfadeMs?: number,
    initialPositionMs = 0,
    automatic = false,
    transition: PlaybackTransition = { origin: "queue", inputAt: performance.now() },
  ): Promise<void> => {
    const targetId = entryIdAt(index);
    diveDebug("playAtIndex:call", {
      index,
      targetId,
      recordHistory,
      crossfadeMs,
      initialPositionMs,
      queueIndex,
      managedDivePreload,
      diveTrackPending,
    });
    if (!targetId) return;
    const navigationId = ++navigationSequence;
    invalidateDivePending(true);
    isHistoryNavigation(
      playbackState.entries,
      pendingNavigationId ?? entryIdAt(queueIndex),
      targetId,
      forwardHistory,
    );
    pendingNavigationId = targetId;
    const prevId = entryIdAt(queueIndex);
    try {
      transition.transactionAt = performance.now();
      const confirmed = await queueExecutor.execute(selectEntry(targetId));
      transition.transactionDoneAt = performance.now();
      if (navigationId !== navigationSequence) return;
      const confirmedIdx = indexForEntryIdInState(confirmed, targetId);
      if (confirmedIdx < 0) return;
      const track = confirmed.entries[confirmedIdx]?.track;
      if (!track) return;
      diveDebug("playAtIndex:selected", {
        index,
        confirmedIdx,
        targetId,
        title: track.title,
        managedDivePreload,
        wasManagedPreload: targetId === managedDivePreload,
        entries: confirmed.entries.map((entry) => ({
          id: entry.id,
          origin: entry.origin,
          title: entry.track.title,
        })),
      });
      if (targetId === managedDivePreload) {
        diveDebug("playAtIndex:consume-managed-preload", { targetId });
        managedDivePreload = null;
      }
      if (recordHistory && prevId && prevId !== targetId) {
        historyIds.push(prevId);
        if (historyIds.length > 100) historyIds.shift();
      }
      playbackQueueUncertain = false;
      applyConfirmedState(confirmed);
      if (pendingSkip) {
        renderDiveQueue(pendingSkip.index);
        return;
      }
      if (nextIndex(false) >= 0) {
        diveDebug("playAtIndex:future-exists-clear-loading", {
          targetId,
          nextIndex: nextIndex(false),
          diveTrackPending,
          diveRequest,
        });
        invalidateDivePending(true);
      }
      syncDiveQueue();
      playTrackItem(track, crossfadeMs, initialPositionMs, targetId, automatic, transition);
      if (isRadioQueue) {
        void player.radioPlayIndex(confirmedIdx).catch(() => {});
        if (radioSnapshot) {
          radioSnapshot = { ...radioSnapshot, current_index: confirmedIdx };
          exploreView.setSnapshot(radioSnapshot);
        }
      }
    } catch (error) {
      console.error("playAtIndex failed", error);
    } finally {
      if (navigationId === navigationSequence) {
        pendingNavigationId = null;
        if (activePlaySeq !== 0 && !pendingSkip) prepareDiveTrack(false, true);
      }
    }
  };

  const indexForEntryIdInState = (state: PlaybackState, id: string): number =>
    state.entries.findIndex((entry) => entry.id === id);

  const nextIndex = (wrap: boolean): number => {
    if (queue.length === 0) return -1;
    const playableIndices = queue
      .map((track, i) => (track.playable !== false ? i : -1))
      .filter((i) => i >= 0);
    if (playableIndices.length === 0) return -1;
    for (let i = queueIndex + 1; i < queue.length; i += 1) {
      if (queue[i]?.playable !== false) return i;
    }
    if (wrap) {
      return playableIndices[0] ?? -1;
    }
    return -1;
  };

  const playNext = (wrap: boolean, intentionalSkip = false, automatic = false): void => {
    const idx = nextIndex(wrap);
    if (idx < 0) return;
    if (intentionalSkip && currentTrack) {
      submitCurrentListen(true, currentTrackFailed);
    }
    void playAtIndex(idx, true, undefined, 0, automatic);
  };

  const setManualDiveSeed = (
    track: Track | null,
    manual = true,
    genre: string | null = null,
    artist: string | null = null,
    reason: "manual_search" | "manual_queue_select" | "other" = "other",
  ): void => {
    diveDebug("setManualDiveSeed:call", {
      trackId: track?.id ?? null,
      title: track?.title ?? null,
      manual,
      genre,
      artist,
      diveRequest,
      managedDivePreload,
    });
    invalidateDivePending(true);
    diveEmptyResult.clear();
    diveTrackAutoplay = false;
    diveSeedReady = diveSeedReady
      .then(() => player.diveSetSeed(track, manual, genre, artist, null, null, reason))
      .then(() => {
        diveDebug("setManualDiveSeed:seed-applied", {
          trackId: track?.id ?? null,
          managedDivePreload,
        });
        return true;
      })
      .catch((error) => {
        console.error("dive seed update failed", error);
        return false;
      });
    void diveSeedReady.then((ready) => {
      if (ready && diveEnabled) prepareDiveTrack(false, Boolean(currentTrack));
      else if (!diveTrackPending) dive.setDiveLoading(false);
    });
  };

  const applyRadioSnapshot = (snap: RadioQueueSnapshot, startPlayingFirst: boolean): void => {
    radioSnapshot = snap;
    exploreView.setSnapshot(snap);
    if (!isRadioQueue && !startPlayingFirst) return;
    if (startPlayingFirst) {
      isRadioQueue = true;
      historyIds = [];
    }
    const entries = snap.items.map((item) => makeEntry(item.track, "manual"));
    let selectedIdx: number | null = null;
    if (startPlayingFirst) {
      selectedIdx = entries.length > 0 ? 0 : null;
    } else if (currentTrack) {
      const idx = entries.findIndex((e) => e.track.id === currentTrack?.id);
      selectedIdx = idx >= 0 ? idx : null;
    }
    const selectedId = selectedIdx !== null ? (entries[selectedIdx]?.id ?? null) : null;
    void queueExecutor
      .execute(replaceQueue(entries, selectedId))
      .then((confirmed) => {
        if (!isRadioQueue) return;
        applyConfirmedState(confirmed);
        if (startPlayingFirst && queue.length > 0) {
          syncDiveQueue();
          playTrackItem(queue[0]!, undefined, 0, selectedId ?? undefined);
        } else if (currentTrack) {
          syncDiveQueue();
          prefetchNext();
        } else {
          syncDiveQueue();
        }
      })
      .catch((error) => console.error("applyRadioSnapshot failed", error));
  };

  const applyPreloadedGenre = (
    track: Track,
    resolved: Awaited<ReturnType<typeof player.enrichTrackGenre>>,
  ): boolean => {
    let changed = false;
    const usableGenres = resolved.genres.filter((genre) => genre.trim());
    if (usableGenres.length > 0) {
      track.genres = usableGenres;
      if (resolved.source !== track.genre_source) track.genre_source_level = undefined;
      track.genre_source = resolved.source;
      track.genre_confidence = resolved.confidence ?? undefined;
      changed = true;
    }
    if (resolved.tags.length > 0 && (!track.tags || track.tags.length === 0)) {
      track.tags = resolved.tags;
      changed = true;
    }
    if (resolved.recording_mbid && !track.recording_mbid) {
      track.recording_mbid = resolved.recording_mbid;
      changed = true;
    }
    return changed;
  };

  const prepareDiveTrack = (autoplay = false, preloadOnly = false, retryEmpty = false): void => {
    if (retryEmpty && !diveTrackPending) diveEmptyResult.clear();
    const expectedPlaySeq = activePlaySeq;
    const confirmedEntryId = activePlaySeq !== 0 ? entryIdAt(queueIndex) : null;
    const eligible = (): boolean =>
      activePlaySeq === expectedPlaySeq &&
      !pendingNavigationId &&
      !pendingSkip &&
      canPrepareDive(playbackState, confirmedEntryId);
    const callInfo = {
      autoplay,
      preloadOnly,
      diveEnabled,
      diveTrackPending,
      diveTrackAutoplay,
      diveRequest,
      currentTrack: currentTrack
        ? { id: currentTrack.id, title: currentTrack.title, artist: currentTrack.artist }
        : null,
      queueLength: queue.length,
      queueIndex,
      isPlaying,
      nextIndex: nextIndex(false),
      managedDivePreload,
    };
    diveDebug("prepareDiveTrack:call", callInfo);
    const blockedReason = !diveEnabled
      ? "dive-disabled"
      : !eligible()
        ? "awaiting-last-occurrence-playing"
        : diveEmptyResult.has(confirmedEntryId, expectedPlaySeq)
          ? "already-returned-no-track"
          : !currentTrack && queue.length === 0 && !autoplay
            ? "empty-queue"
            : !autoplay && !preloadOnly && isPlaying
              ? "already-playing"
              : nextIndex(false) >= 0
                ? "future-track-exists"
                : null;
    if (blockedReason) {
      diveDebug("prepareDiveTrack:skip", { ...callInfo, blockedReason });
      if (!diveTrackPending) dive.setDiveLoading(false);
      return;
    }
    if (diveTrackPending) {
      diveDebug("prepareDiveTrack:already-pending", callInfo);
      diveTrackAutoplay ||= autoplay;
      if (retryEmpty) divePendingRetry.request();
      return;
    }
    divePendingRetry.take();
    diveTrackPending = true;
    dive.setDiveLoading(true);
    diveTrackAutoplay = autoplay;
    const request = ++diveRequest;
    const expectedTrack = currentTrack;
    const waitStartedAt = performance.now();
    let retryAfterNull = false;
    let retryAfterContextChange = false;
    diveDebug("prepareDiveTrack:start", {
      ...callInfo,
      request,
      expectedTrackId: expectedTrack?.id ?? null,
    });
    void Promise.all([diveSeedReady, playbackFeedback])
      .then(async ([ready]) => {
        diveDebug("prepareDiveTrack:seed-ready", {
          request,
          ready,
          diveEnabled,
          managedDivePreload,
          diveTrackAutoplay,
        });
        if (!ready) return;
        const result = await queueExecutor.appendDive(
          confirmedEntryId,
          () =>
            request === diveRequest && diveEnabled && eligible() && currentTrack === expectedTrack,
          player.diveAppendToPlaybackQueue,
        );
        const recommendationWaitDoneAt = performance.now();
        const recommendationWaitMs = recommendationWaitDoneAt - waitStartedAt;
        if (result.invoked) {
          recordPlaybackTiming("recommendation_wait", {
            request,
            autoplay: diveTrackAutoplay,
            wait_ms: recommendationWaitMs,
            appended: Boolean(result.after),
            failed: Boolean(result.failure),
          });
        }
        if (!result.invoked) {
          const latest = result.before;
          if (
            request === diveRequest &&
            eligible() &&
            currentTrack === expectedTrack &&
            latest.revision > playbackState.revision &&
            (latest.entries[latest.current_index ?? -1]?.id ?? null) === confirmedEntryId
          ) {
            applyConfirmedState(latest);
            syncDiveQueue();
            if (diveTrackAutoplay && nextIndex(false) >= 0) playNext(false, false, true);
            else prefetchNext();
          }
          return;
        }
        if (result.failure) {
          const confirmed = result.after;
          if (
            confirmed &&
            confirmed.revision >= playbackState.revision &&
            !pendingNavigationId &&
            !pendingSkip &&
            (confirmed.entries[confirmed.current_index ?? -1]?.id ?? null) === entryIdAt(queueIndex)
          ) {
            applyConfirmedState(confirmed);
            syncDiveQueue();
            saveSession();
          }
          if (request === diveRequest && result.failure.type === "context_changed") {
            const retryKey = `${confirmedEntryId ?? ""}:${expectedPlaySeq}`;
            if (diveContextRetryKey !== retryKey) {
              diveContextRetryKey = retryKey;
              diveContextRetries = 0;
            }
            if (diveContextRetries < MAX_DIVE_CONTEXT_RETRIES) {
              diveContextRetries += 1;
              retryAfterContextChange = true;
            }
          }
          console.error(
            "dive append failed; not replaying",
            result.failure,
            result.error,
            result.readError,
          );
          return;
        }
        if (!result.after) {
          if (request === diveRequest) {
            diveEmptyResult.record(confirmedEntryId, expectedPlaySeq);
            retryAfterNull = true;
          }
          return;
        }
        diveContextRetries = 0;
        diveContextRetryKey = "";
        const confirmed = result.after;
        const knownIds = new Set(result.before.entries.map((entry) => entry.id));
        const appended = confirmed.entries.find((entry) => entry.id === result.playbackEntryId);
        const newEntry =
          appended && appended.origin === "dive" && !knownIds.has(appended.id) ? appended : null;
        if (
          request !== diveRequest ||
          !diveEnabled ||
          !eligible() ||
          currentTrack !== expectedTrack ||
          confirmed.revision < playbackState.revision
        ) {
          const reconcileSeq = activePlaySeq;
          void queueExecutor
            .read()
            .then((latest) => {
              if (
                activePlaySeq !== reconcileSeq ||
                pendingNavigationId ||
                pendingSkip ||
                latest.revision <= playbackState.revision ||
                (latest.entries[latest.current_index ?? -1]?.id ?? null) !== entryIdAt(queueIndex)
              )
                return;
              applyConfirmedState(latest);
              syncDiveQueue();
              saveSession();
            })
            .catch((error) => console.error("dive queue reconciliation failed", error));
          return;
        }
        if (!newEntry) {
          if (
            confirmed.entries[confirmed.current_index ?? -1]?.id === confirmedEntryId ||
            (confirmedEntryId === null && confirmed.entries.length === 0)
          ) {
            applyConfirmedState(confirmed);
            syncDiveQueue();
          }
          return;
        }
        const { id: diveEntryId, track } = newEntry;
        const appendedIndex = indexForEntryIdInState(confirmed, diveEntryId);
        isRadioQueue = false;
        diveDebug("prepareDiveTrack:queue-appended", {
          request,
          diveEntryId,
          appendedIndex,
          entries: confirmed.entries.map((entry) => ({
            id: entry.id,
            origin: entry.origin,
            title: entry.track.title,
          })),
          currentIndex: confirmed.current_index,
          revision: confirmed.revision,
        });
        {
          if (
            confirmed.revision < playbackState.revision &&
            !playbackState.entries.some((entry) => entry.id === diveEntryId)
          )
            return;
          managedDivePreload = diveEntryId;
          dive.markDiveTrack(track, diveEntryId);
          applyConfirmedState(confirmed);
          dive.setDiveLoading(false, false);
          syncDiveQueue();
          prefetchNext();
          const selectPrepared = async (): Promise<boolean> => {
            let selected = false;
            let state: PlaybackState;
            const selectStartedAt = performance.now();
            try {
              state = await queueExecutor.selectDive(
                diveEntryId,
                confirmedEntryId,
                () =>
                  request === diveRequest &&
                  diveEnabled &&
                  diveTrackAutoplay &&
                  activePlaySeq === expectedPlaySeq &&
                  !pendingNavigationId &&
                  !pendingSkip &&
                  currentTrack === expectedTrack,
                (selectedState) => {
                  const selectDoneAt = performance.now();
                  selected = true;
                  if (confirmedEntryId) {
                    historyIds.push(confirmedEntryId);
                    if (historyIds.length > 100) historyIds.shift();
                  }
                  managedDivePreload = null;
                  applyConfirmedState(selectedState);
                  syncDiveQueue();
                  playTrackItem(
                    selectedState.entries[selectedState.current_index!]!.track,
                    0,
                    0,
                    diveEntryId,
                    true,
                    {
                      origin: "dive",
                      inputAt: waitStartedAt,
                      recommendationWaitMs,
                      transactionAt: selectStartedAt,
                      transactionDoneAt: selectDoneAt,
                    },
                  );
                },
              );
            } catch (error) {
              if (!(error instanceof DiveCompensationError)) throw error;
              console.error("dive cursor compensation failed", error);
              const latest = error.state;
              const cursor = latest?.entries[latest.current_index ?? -1]?.id ?? null;
              if (
                activePlaySeq === expectedPlaySeq &&
                (!latest || cursor !== entryIdAt(queueIndex))
              ) {
                if (!latest) playbackQueueUncertain = true;
                flushListeningTime();
                activePlaySeq += 1;
                isPlaying = false;
                transport.toggleAttribute("playing", false);
                transport.toggleAttribute("error", true);
                transport.setAttribute("error-message", "Playback queue synchronization failed");
                progress.toggleAttribute("loading", false);
                void player
                  .stop()
                  .catch((stopError) =>
                    console.error("player stop after cursor failure failed", stopError),
                  );
                if (
                  latest &&
                  !pendingNavigationId &&
                  !pendingSkip &&
                  latest.revision >= playbackState.revision
                ) {
                  playbackQueueUncertain = false;
                  applyConfirmedState(latest);
                  currentTrack = queue[queueIndex] ?? null;
                  pendingRestorePlay = Boolean(currentTrack);
                  lastPositionMs = 0;
                  if (currentTrack) {
                    setNowPlaying(currentTrack);
                    searchView.setActiveTrackId(currentTrack.id);
                    searchView.setPlaybackState(currentTrack, false);
                    progress.setAttribute("position", "0");
                    progress.setAttribute(
                      "duration",
                      String(Math.round(currentTrack.duration_ms / 1000)),
                    );
                  } else {
                    clearNowPlaying();
                  }
                  syncDiveQueue();
                  saveSession();
                }
              } else if (
                latest &&
                !pendingNavigationId &&
                !pendingSkip &&
                cursor === entryIdAt(queueIndex)
              ) {
                applyConfirmedState(latest);
                syncDiveQueue();
              }
              return false;
            }
            if (
              !selected &&
              !pendingNavigationId &&
              !pendingSkip &&
              (state.entries[state.current_index ?? -1]?.id ?? null) === entryIdAt(queueIndex)
            ) {
              applyConfirmedState(state);
              syncDiveQueue();
            }
            return selected;
          };
          if (diveTrackAutoplay && (await selectPrepared())) return;
          diveDebug("prepareDiveTrack:preload-enrich-start", {
            request,
            diveEntryId,
            managedDivePreload,
            trackId: track.id,
            title: track.title,
          });
          try {
            const settings = await player.getRecommendationSettings();
            diveDebug("prepareDiveTrack:preload-settings", {
              diveEntryId,
              managedDivePreload,
              hasOptionalToken: settings.has_optional_token,
              stillManaged: managedDivePreload === diveEntryId,
            });
            if (settings.has_optional_token && managedDivePreload === diveEntryId) {
              const enrichment = player.enrichTrackGenre({
                artist: track.artist,
                title: track.title,
                durationMs: track.duration_ms,
                genreSource: track.genre_source ?? null,
                genres: track.genres ?? [],
                tags: track.tags ?? [],
                recordingMbid: track.recording_mbid ?? null,
                trackId: track.id,
              });
              let timeoutId: number | null = null;
              const outcome = await Promise.race([
                enrichment.then((resolved) => ({ kind: "resolved" as const, resolved })),
                new Promise<{ kind: "timeout" }>((resolve) => {
                  timeoutId = window.setTimeout(
                    () => resolve({ kind: "timeout" }),
                    DIVE_PRELOAD_GENRE_WAIT_MS,
                  );
                }),
              ]);
              if (timeoutId !== null) window.clearTimeout(timeoutId);
              if (outcome.kind === "resolved") {
                diveDebug("prepareDiveTrack:preload-enriched", {
                  diveEntryId,
                  managedDivePreload,
                  stillManaged: managedDivePreload === diveEntryId,
                  genres: outcome.resolved.genres,
                  source: outcome.resolved.source,
                  confidence: outcome.resolved.confidence,
                  tags: outcome.resolved.tags,
                  recordingMbid: outcome.resolved.recording_mbid,
                });
                if (managedDivePreload !== diveEntryId) return;
                applyPreloadedGenre(track, outcome.resolved);
              } else {
                diveDebug("prepareDiveTrack:preload-enrichment-timeout", {
                  diveEntryId,
                  waitMs: DIVE_PRELOAD_GENRE_WAIT_MS,
                });
                void enrichment
                  .then((resolved) => {
                    if (!playbackState.entries.some((entry) => entry.id === diveEntryId)) return;
                    if (applyPreloadedGenre(track, resolved)) {
                      syncDiveQueue();
                      saveSession();
                    }
                  })
                  .catch((error) => {
                    console.error("late preload genre enrichment failed", error);
                  });
              }
            }
          } catch (error) {
            diveDebug("prepareDiveTrack:preload-enrich-failed", {
              diveEntryId,
              managedDivePreload,
              error: String(error),
            });
          }
          if (
            managedDivePreload !== diveEntryId ||
            !playbackState.entries.some((entry) => entry.id === diveEntryId)
          )
            return;
          syncDiveQueue();
          saveSession();
          if (diveTrackAutoplay) await selectPrepared();
          return;
        }
      })
      .catch((error) => {
        diveDebug("prepareDiveTrack:request-failed", {
          request,
          error: String(error),
          diveRequest,
          diveTrackPending,
        });
        console.error("dive track request failed", error);
      })
      .finally(() => {
        const stale = request !== diveRequest;
        const retryAutoplay = diveTrackAutoplay;
        const wasPreload = preloadOnly;
        const pendingRetry = !stale && divePendingRetry.take();
        const shouldRetry =
          !stale &&
          diveEnabled &&
          eligible() &&
          ((retryAfterNull && pendingRetry) || retryAfterContextChange);
        diveDebug("prepareDiveTrack:finally", {
          request,
          diveRequest,
          stale,
          retryAutoplay,
          wasPreload,
          shouldRetryEmpty: shouldRetry,
          diveEnabled,
          currentTrackId: currentTrack?.id ?? null,
        });
        if (stale) return;
        diveTrackPending = false;
        if (shouldRetry) {
          prepareDiveTrack(retryAutoplay, !retryAutoplay, true);
          return;
        }
        dive.setDiveLoading(false);
      });
  };

  const startRadioSession = (mode: RadioMode, depth?: number): void => {
    consecutiveRadioSkips = 0;
    if (mode.mode === "genre_radio") {
      setManualDiveSeed(null, false, mode.genre);
    } else if (mode.mode === "deep_discovery") {
      setManualDiveSeed(null, false, mode.seed_genre);
    } else if (mode.mode === "artist_radio" || mode.mode === "track_radio") {
      setManualDiveSeed(currentTrack, false, null, mode.artist);
    } else {
      setManualDiveSeed(null, false);
    }
    exploreView.setLoading(true);
    void player
      .radioStart(mode, depth)
      .then((snap) => {
        if (currentTrack && snap.items.length > 0) {
          submitCurrentListen(true, currentTrackFailed);
        }
        applyRadioSnapshot(snap, snap.items.length > 0);
      })
      .catch((err) => {
        exploreView.setLoading(false, `Radio failed: ${String(err)}`);
      });
  };

  const sendTrackFeedback = (eventType: FeedbackType, syncLiked = true): void => {
    if (!currentTrack) return;
    const rItem = currentRadioItem();
    const targetTrack = currentTrack;
    void player
      .submitFeedback({
        track: targetTrack ?? undefined,
        playbackId: targetTrack?.id === currentTrack?.id ? currentPlaybackId : null,
        trackId: targetTrack.id,
        artist: targetTrack.artist,
        title: targetTrack.title,
        recordingMbid: rItem?.recording_mbid ?? null,
        artistMbid: rItem?.artist_mbid ?? null,
        tags: rItem?.tags ?? [],
        eventType,
        discoveryTier: rItem?.discovery_tier,
        popularityTier: rItem?.popularity_tier ?? null,
      })
      .then((res) => {
        if (syncLiked && currentTrack?.id === targetTrack.id) {
          nowPlaying.setLiked(res.explicit_state === "liked");
          nowPlaying.setDisliked(res.explicit_state === "disliked");
        }
        if (!settingsView.hidden) void settingsView.refresh();
        if (isRadioQueue && currentTrack?.id === targetTrack.id) {
          applyRadioSnapshot(res.snapshot, false);
        }
        if (eventType === "dislike" && currentTrack?.id === targetTrack.id) {
          const nextIdx = isRadioQueue ? Math.min(queueIndex, queue.length - 1) : queueIndex + 1;
          if (nextIdx >= 0 && nextIdx < queue.length && queue[nextIdx]?.id !== targetTrack.id) {
            submitCurrentListen(true, currentTrackFailed);
            void playAtIndex(nextIdx, false, undefined, 0, true);
          } else if (diveEnabled) {
            prepareDiveTrack(true);
          }
        }
      })
      .catch((err) => console.error("feedback error", err));
  };

  searchView.addEventListener("track-enqueue", (event) => {
    const detail = (event as CustomEvent<{ track?: Track; tracks?: Track[]; shuffle?: boolean }>)
      .detail;
    const tracks = (detail.tracks ?? (detail.track ? [detail.track] : [])).filter(
      (track) => track.playable !== false,
    );
    if (!tracks.length || isRadioQueue) {
      event.preventDefault();
      return;
    }

    const newEntries = tracks.map((track) => makeEntry(track, "manual"));
    const shouldShuffle = Boolean(detail.shuffle);
    void queueExecutor
      .execute((state) => {
        if (state.entries.length === 0) {
          const ordered = shouldShuffle
            ? (shuffleUpcomingEntries()({
                revision: state.revision,
                entries: newEntries,
                current_index: null,
                exclusions: state.exclusions,
              })?.entries ?? newEntries)
            : newEntries;
          return {
            entries: ordered,
            current_index: ordered.length > 0 ? 0 : null,
            exclusions: state.exclusions,
          };
        }
        return insertEntriesAfterCurrent(newEntries, shouldShuffle)(state);
      })
      .then((confirmed) => {
        const wasEmpty = queue.length === 0 && !currentTrack;
        applyConfirmedState(confirmed);
        prefetchedForIndex = -1;
        if (wasEmpty && queueIndex >= 0 && queue[queueIndex]) {
          syncDiveQueue();
          playTrackItem(queue[queueIndex]!, undefined, 0, entryIdAt(queueIndex) ?? undefined);
        } else {
          prefetchNext();
          syncDiveQueue();
          saveSession();
        }
        dive.notifyTracksAdded(tracks.length);
      })
      .catch((error) => console.error("queue-add failed", error));
  });

  searchView.addEventListener("track-select", (event) => {
    const detail = (event as CustomEvent<{ track: Track; queue?: Track[] }>).detail;
    if (detail.track.playable === false) return;
    const transition: PlaybackTransition = { origin: "manual", inputAt: performance.now() };
    cancelQueuedSkip();
    if (currentTrack) {
      submitCurrentListen(true, currentTrackFailed);
    }
    isRadioQueue = false;
    consecutiveRadioSkips = 0;
    const list = (detail.queue ?? [detail.track]).filter((item) => item.playable !== false);
    const idx = list.findIndex((item) => item.id === detail.track.id);
    const entries = (idx >= 0 ? list : [detail.track]).map((item) => makeEntry(item, "manual"));
    const selectedEntry = entries[idx >= 0 ? idx : 0]!;
    const navigationId = ++navigationSequence;
    pendingNavigationId = selectedEntry.id;
    invalidateDivePending(true);
    transition.transactionAt = performance.now();
    void queueExecutor
      .execute(replaceQueue(entries, selectedEntry.id))
      .then((confirmed) => {
        transition.transactionDoneAt = performance.now();
        if (navigationId !== navigationSequence) return;
        historyIds = [];
        playbackQueueUncertain = false;
        applyConfirmedState(confirmed);
        syncDiveQueue();
        if (detail.queue) dive.showQueueNotification(t("playlistStarted"), "profile");
        playTrackItem(selectedEntry.track, undefined, 0, selectedEntry.id, false, transition);
        setManualDiveSeed(detail.track, true, null, null, "manual_search");
      })
      .catch((error) => console.error("track-select failed", error))
      .finally(() => {
        if (navigationId === navigationSequence) {
          pendingNavigationId = null;
          if (loggedPlaySeq === activePlaySeq) prepareDiveTrack(false, true);
        }
      });
  });

  dive.addEventListener("queue-select", (event) => {
    cancelQueuedSkip();
    const detail = (event as CustomEvent<{ index: number; track: Track }>).detail;
    if (detail.track.playable === false) return;
    const currentId = pendingNavigationId ?? entryIdAt(queueIndex);
    const targetId = entryIdAt(detail.index);
    if (!targetId) return;
    if (targetId === currentId) {
      if (playbackQueueUncertain) {
        void playAtIndex(detail.index);
        return;
      }
      if (!isPlaying && currentTrack) {
        if (pendingRestorePlay) playTrackItem(currentTrack, 0, lastPositionMs, targetId);
        else void player.resume();
      }
      return;
    }
    if (currentTrack) {
      submitCurrentListen(true, currentTrackFailed);
    }
    void playAtIndex(detail.index);
  });

  dive.addEventListener("queue-reorder", (event) => {
    const { fromIndex, toIndex } = (
      event as CustomEvent<{ fromIndex: number; toIndex: number; fromSlot: number; toSlot: number }>
    ).detail;
    if (playbackState.entries[fromIndex]?.id === managedDivePreload) {
      diveDebug("queue-reorder:clear-managed-preload", { fromIndex, toIndex, managedDivePreload });
      managedDivePreload = null;
    }
    const fromEntry = playbackState.entries[fromIndex];
    if (
      !fromEntry ||
      fromIndex < 0 ||
      fromIndex >= queue.length ||
      toIndex < 0 ||
      toIndex >= queue.length ||
      fromIndex === toIndex
    ) {
      return;
    }
    const anchorEntry =
      toIndex > fromIndex
        ? (playbackState.entries[toIndex + 1] ?? null)
        : (playbackState.entries[toIndex] ?? null);
    void queueExecutor
      .execute(moveEntryBefore(fromEntry.id, anchorEntry?.id ?? null))
      .then((confirmed) => {
        applyConfirmedState(confirmed);
        if (isRadioQueue && radioSnapshot) {
          const items = [...radioSnapshot.items];
          const [movedItem] = items.splice(fromIndex, 1);
          if (movedItem) {
            items.splice(toIndex, 0, movedItem);
          }
          radioSnapshot = { ...radioSnapshot, items, current_index: queueIndex };
          exploreView.setSnapshot(radioSnapshot);
        }
        prefetchedForIndex = -1;
        prefetchNext();
        saveSession();
        syncDiveQueue();
      })
      .catch((error) => console.error("queue-reorder failed", error));
  });

  dive.addEventListener("queue-clear", () => {
    invalidateDivePending(true);
    managedDivePreload = null;
    if (currentTrack) submitCurrentListen(true, currentTrackFailed);
    if (isRadioQueue) void player.radioCancel().catch(() => {});
    isRadioQueue = false;
    radioSnapshot = null;
    void queueExecutor
      .execute(replaceQueue([], null))
      .then(async (confirmed) => {
        historyIds = [];
        applyConfirmedState(confirmed);
        const kept = currentTrack;
        currentTrack = null;
        /* Preserve the Session Anchor if one exists: do not touch the seed or
        change the anchor revision. Otherwise fall back to the current track
        (if playing) or the personal profile (null). */
        const anchorExists = await player.diveSessionAnchorExists();
        if (!anchorExists) {
          setManualDiveSeed(kept, false);
        }
        isPlaying = false;
        transport.toggleAttribute("playing", false);
        prefetchedForIndex = -1;
        activePlaySeq += 1;
        void player.stop().catch(() => {});
        clearNowPlaying();
        syncDiveQueue();
        dive.showQueueNotification(t("queueCleared"), "trash");
        saveSession();
      })
      .catch((error) => console.error("queue-clear failed", error));
  });

  dive.addEventListener("queue-remove", (event) => {
    const { index } = (event as CustomEvent<{ index: number; track?: Track }>).detail;
    const targetEntry = playbackState.entries[index];
    if (!targetEntry) return;
    if (targetEntry.id === managedDivePreload) {
      diveDebug("queue-remove:drop-managed-preload", { id: targetEntry.id, index });
      managedDivePreload = null;
    }
    invalidateDivePending(true);

    const removedWasCurrent = targetEntry.id === entryIdAt(queueIndex);
    if (removedWasCurrent && currentTrack) {
      submitCurrentListen(true, currentTrackFailed);
    }

    void queueExecutor
      .execute(removeEntry(targetEntry.id))
      .then((confirmed) => {
        applyConfirmedState(confirmed);
        if (isRadioQueue && radioSnapshot) {
          const items = radioSnapshot.items.filter((_, i) => i !== index);
          radioSnapshot = { ...radioSnapshot, items, current_index: confirmed.current_index };
          exploreView.setSnapshot(radioSnapshot);
        }

        if (queue.length === 0) {
          historyIds = [];
          currentTrack = null;
          setManualDiveSeed(null, false);
          isPlaying = false;
          transport.toggleAttribute("playing", false);
          prefetchedForIndex = -1;
          activePlaySeq += 1;
          void player.stop().catch(() => {});
          clearNowPlaying();
          saveSession();
          syncDiveQueue();
          dive.notifyTracksRemoved(1);
          return;
        }

        if (removedWasCurrent) {
          prefetchedForIndex = -1;
          syncDiveQueue();
          const current = queue[queueIndex];
          if (current) playTrackItem(current, undefined, 0, entryIdAt(queueIndex) ?? undefined);
          dive.notifyTracksRemoved(1);
          return;
        }

        prefetchedForIndex = -1;
        prefetchNext();
        saveSession();
        syncDiveQueue();
        dive.notifyTracksRemoved(1);
        prepareDiveTrack(false, true);
      })
      .catch((error) => console.error("queue-remove failed", error));
  });

  exploreView.addEventListener("radio-start", (event) => {
    const detail = (event as CustomEvent<{ mode: RadioMode; depth: number }>).detail;
    startRadioSession(detail.mode, detail.depth);
  });

  exploreView.addEventListener("seed-select", (event) => {
    const seed = (event as CustomEvent<{ seed: string }>).detail.seed;
    setManualDiveSeed(null, false, seed === "for_you" ? null : seed);
  });

  exploreView.addEventListener("radio-select-index", (event) => {
    const idx = (event as CustomEvent<{ index: number }>).detail.index;
    if (currentTrack) {
      submitCurrentListen(true, currentTrackFailed);
    }
    isRadioQueue = true;
    if (radioSnapshot) {
      const entries = radioSnapshot.items.map((i) => makeEntry(i.track, "manual"));
      const selectedId = entries[idx]?.id ?? null;
      void queueExecutor
        .execute(replaceQueue(entries, selectedId))
        .then((confirmed) => {
          if (!isRadioQueue) return;
          applyConfirmedState(confirmed);
          syncDiveQueue();
          const track = queue[queueIndex];
          if (track) playTrackItem(track, undefined, 0, entryIdAt(queueIndex) ?? undefined);
        })
        .catch((error) => console.error("radio-select-index failed", error));
      return;
    }
    void playAtIndex(idx);
  });

  exploreView.addEventListener("explore-feedback", (event) => {
    const eventType = (event as CustomEvent<{ eventType: FeedbackType }>).detail.eventType;
    sendTrackFeedback(eventType);
  });

  exploreView.addEventListener("explore-seed-current", (event) => {
    if (!currentTrack) return;
    const kind = (event as CustomEvent<{ kind: "track" | "artist" }>).detail.kind;
    const mode: RadioMode =
      kind === "track"
        ? {
            mode: "track_radio",
            artist: currentTrack.artist,
            title: currentTrack.title,
            track_id: currentTrack.id,
          }
        : { mode: "artist_radio", artist: currentTrack.artist };
    startRadioSession(mode);
  });

  nowPlaying.addEventListener("like-toggle", (event) => {
    const liked = (event as CustomEvent<{ liked: boolean }>).detail.liked;
    if (currentTrack) {
      explicitStateOverride.set(currentTrack.id, liked ? "liked" : "none");
      dive.showQueueNotification(
        t(liked ? "trackLiked" : "likeRemoved"),
        liked ? "heart_filled" : "heart",
      );
    }
    if (liked) {
      sendTrackFeedback("like");
    } else {
      sendTrackFeedback("unlike");
    }
  });

  nowPlaying.addEventListener("dislike-toggle", (event) => {
    if (!currentTrack) return;
    const disliked = (event as CustomEvent<{ disliked: boolean }>).detail.disliked;
    explicitStateOverride.set(currentTrack.id, disliked ? "disliked" : "none");
    dive.showQueueNotification(
      t(disliked ? "trackDisliked" : "dislikeRemoved"),
      disliked ? "broken_heart_filled" : "broken_heart",
    );
    sendTrackFeedback(disliked ? "dislike" : "undislike");
  });

  settingsView.addEventListener("settings-updated", () => {
    void player
      .radioSnapshot()
      .then((snap) => exploreView.setSnapshot(snap))
      .catch(() => {});
  });

  const resumeRestoredTrack = (): void => {
    if (!currentTrack) return;
    const entryId = entryIdAt(queueIndex);
    playTrackItem(currentTrack, 0, lastPositionMs, entryId ?? undefined, entryId !== null);
  };

  transport.addEventListener("transport-toggle", (event) => {
    cancelQueuedSkip();
    const detail = (event as CustomEvent<{ playing: boolean }>).detail;
    if (detail.playing && playbackQueueUncertain) {
      transport.toggleAttribute("playing", false);
      return;
    }
    if (!currentTrack) {
      if (detail.playing && diveEnabled && queue.length === 0) {
        prepareDiveTrack(true);
      } else if (detail.playing && queueIndex < 0 && nextIndex(false) >= 0) {
        void playAtIndex(nextIndex(false), true, undefined, 0, true);
      } else if (detail.playing) {
        transport.toggleAttribute("playing", false);
      }
      return;
    }
    if (currentTrack)
      dive.showQueueNotification(
        t(detail.playing ? "playback" : "pause"),
        detail.playing ? "play" : "pause",
      );
    if (detail.playing) {
      if (pendingRestorePlay && currentTrack) {
        resumeRestoredTrack();
      } else {
        void player.resume();
      }
    } else {
      void player.pause();
    }
  });

  transport.addEventListener("transport-prev", () => {
    queueSkip(-1);
  });

  transport.addEventListener("transport-next", () => {
    queueSkip(1);
  });

  const isEditingTarget = (target: EventTarget | null): boolean => {
    if (!(target instanceof HTMLElement)) return false;
    return (
      target.isContentEditable ||
      !!target.closest("input, textarea, select, [contenteditable]:not([contenteditable='false'])")
    );
  };

  const togglePlayback = (): void => {
    cancelQueuedSkip();
    if (playbackQueueUncertain) return;
    if (!currentTrack) {
      if (diveEnabled && queue.length === 0) prepareDiveTrack(true);
      else if (queueIndex < 0 && nextIndex(false) >= 0)
        void playAtIndex(nextIndex(false), true, undefined, 0, true);
      return;
    }
    dive.showQueueNotification(t(isPlaying ? "pause" : "playback"), isPlaying ? "pause" : "play");
    if (isPlaying) {
      void player.pause();
    } else if (pendingRestorePlay) {
      resumeRestoredTrack();
    } else {
      void player.resume();
    }
  };

  searchView.addEventListener("artist-playback-toggle", togglePlayback);
  for (const target of [meta, searchView]) {
    target.addEventListener("author-select", (event) => {
      if (target === meta && !currentTrack) return;
      const author = (event as CustomEvent<{ author?: string }>).detail?.author?.trim();
      if (author) searchView.search(author);
    });
  }

  const queueSkip = (dir: 1 | -1): void => {
    // A replacement is in flight. Its selected entry is not in this snapshot yet.
    if (pendingNavigationId && indexForEntryIdInState(playbackState, pendingNavigationId) < 0)
      return;
    const transition: PlaybackTransition = {
      origin: dir === 1 ? "next" : "previous",
      inputAt: performance.now(),
    };
    if (dir === 1 && diveEnabled && !pendingSkip && nextIndex(false) < 0) {
      dive.showQueueNotification(t("nextTrack"), "skip_next");
      const expectedPlay = activePlaySeq;
      const expectedNavigation = navigationSequence;
      const currentEntryId = entryIdAt(queueIndex);
      // An append can have committed before its recommendation IPC returns.
      void queueExecutor
        .read()
        .then((latest) => {
          if (
            activePlaySeq !== expectedPlay ||
            navigationSequence !== expectedNavigation ||
            pendingNavigationId ||
            pendingSkip ||
            (latest.entries[latest.current_index ?? -1]?.id ?? null) !== currentEntryId
          )
            return;
          if (latest.revision > playbackState.revision) {
            applyConfirmedState(latest);
            syncDiveQueue();
          }
          const next = nextIndex(false);
          if (next >= 0) {
            if (currentTrack) submitCurrentListen(true, currentTrackFailed);
            void playAtIndex(next, true, undefined, 0, true, transition);
          } else {
            prepareDiveTrack(true, false, true);
          }
        })
        .catch((error) => console.error("Next queue lookup failed", error));
      return;
    }
    if (queue.length === 0) return;
    if (queue.length === 1 && currentTrack) {
      cancelQueuedSkip();
      submitCurrentListen(true, currentTrackFailed);
      sendTrackFeedback("manual_replay", false);
      void playAtIndex(queueIndex, false, 0, 0, false, transition);
      return;
    }
    const navigatingIndex = pendingNavigationId
      ? indexForEntryIdInState(playbackState, pendingNavigationId)
      : -1;
    const index = pendingSkip?.index ?? (navigatingIndex >= 0 ? navigatingIndex : queueIndex);
    if (!queue.some((track, i) => (dir === 1 ? i > index : i < index) && track.playable !== false))
      return;
    dive.showQueueNotification(
      t(dir === 1 ? "nextTrack" : "previousTrack"),
      dir === 1 ? "skip_next" : "skip_previous",
    );
    pendingSkip = stepQueuedSkip(
      queue,
      pendingSkip ?? { index, history: computeHistoryIndices(), seekToStart: false },
      dir,
      repeat,
    );
    renderDiveQueue(pendingSkip.index);
    if (skipTimer) window.clearTimeout(skipTimer);
    skipTimer = window.setTimeout(() => {
      const target = pendingSkip;
      skipTimer = 0;
      pendingSkip = null;
      if (!target) return;
      const targetId = entryIdAt(target.index);
      if (
        targetId &&
        (target.index !== queueIndex ||
          pendingNavigationId ||
          (currentPlaybackEntryId !== null && targetId !== currentPlaybackEntryId))
      ) {
        if (currentTrack) submitCurrentListen(true, currentTrackFailed);
        setHistoryFromIndices(target.history);
        void playAtIndex(target.index, false, undefined, 0, dir === 1, transition);
      } else if (target.seekToStart) {
        sendTrackFeedback("manual_replay", false);
        lastPositionMs = 0;
        dive.setPosition(0);
        progress.setAttribute("position", "0");
        void player.seek(0);
      } else {
        dive.setPosition(lastPositionMs);
      }
    }, SKIP_SETTLE_MS);
  };

  const adjustVolume = (delta: number): void => {
    const next = Math.min(1, Math.max(0, currentVolume + delta));
    currentVolume = next;
    currentMuted = next <= 0;
    volume.setAttribute("volume", String(next));
    volume.toggleAttribute("muted", currentMuted);
    dive.showQueueNotification(
      currentMuted ? t("muted") : t("volume", { value: Math.round(next * 100) }),
      currentMuted ? "volume_mute" : "volume",
    );
    saveSession();
    void player.setVolume(currentMuted ? 0 : currentVolume);
  };

  const seekBy = (deltaMs: number): void => {
    const durationMs = currentTrack?.duration_ms ?? 0;
    if (deltaMs < 0 && lastPositionMs + deltaMs < 0) {
      const previous = stepQueuedSkip(
        queue,
        { index: queueIndex, history: computeHistoryIndices(), seekToStart: false },
        -1,
        false,
      );
      const previousTrack = queue[previous.index];
      if (previous.index !== queueIndex && previousTrack) {
        cancelQueuedSkip();
        if (currentTrack) submitCurrentListen(true, currentTrackFailed);
        setHistoryFromIndices(previous.history);
        const duration = previousTrack.duration_ms;
        const position = Math.max(0, duration + lastPositionMs + deltaMs);
        void playAtIndex(previous.index, false, 0, Math.min(position, Math.max(0, duration - 1)));
        return;
      }
    }
    if (deltaMs > 0 && durationMs > 0 && lastPositionMs + deltaMs >= durationMs) {
      const next = nextIndex(false);
      const nextTrack = queue[next];
      if (nextTrack || (queue.length === 1 && queueIndex === 0)) {
        cancelQueuedSkip();
        if (currentTrack) submitCurrentListen(false, currentTrackFailed);
        const position = nextTrack
          ? Math.min(lastPositionMs + deltaMs - durationMs, Math.max(0, nextTrack.duration_ms - 1))
          : 0;
        void playAtIndex(next >= 0 ? next : queueIndex, next >= 0, 0, position);
        return;
      }
    }
    const next = Math.min(Math.max(lastPositionMs + deltaMs, 0), durationMs || 0);
    dive.notifySeek(next - lastPositionMs, next);
    lastPositionMs = next;
    dive.setPosition(next);
    if (durationMs > 0) {
      (progress as TrackProgress).seekTo(next / durationMs);
    }
    void player.seek(next);
  };

  const likeButton = (): HTMLElement | null =>
    nowPlaying.querySelector<HTMLElement>(".now-playing__like");

  const transportPress = (which: "toggle" | "prev" | "next"): void =>
    (transport as TransportControls).press(which);

  const onKeyDown = (event: KeyboardEvent): void => {
    if (
      !document.querySelector("modal-dialog[open]") &&
      (event.ctrlKey || event.metaKey) &&
      !event.altKey &&
      (event.code === "KeyK" || event.key.toLowerCase() === "k" || event.keyCode === 75) &&
      !event.repeat
    ) {
      event.preventDefault();
      event.stopPropagation();
      if (activeTab === "settings") settingsSearchInput.focusAndSelect();
      else searchView.focusSearch();
      return;
    }
    if (event.key === "F11" && !event.repeat) {
      event.preventDefault();
      void player
        .toggleFullscreen()
        .then(() => {
          window.dispatchEvent(new Event("resize"));
        })
        .catch(() => {
          if (document.fullscreenElement) {
            void document.exitFullscreen().catch(() => {});
          } else {
            void document.documentElement.requestFullscreen().catch(() => {});
          }
        });
      return;
    }
    if (event.defaultPrevented) return;
    const code = event.code;
    const key = event.key;
    const keyCode = event.keyCode;
    const is = (...codes: string[]): boolean => codes.includes(code);

    // Media keys work regardless of focus
    if (is("MediaPlayPause") || key === "MediaPlayPause" || keyCode === 179) {
      event.preventDefault();
      transportPress("toggle");
      togglePlayback();
      return;
    }
    if (is("MediaTrackNext") || key === "MediaTrackNext" || keyCode === 176) {
      event.preventDefault();
      transportPress("next");
      queueSkip(1);
      return;
    }
    if (is("MediaTrackPrevious") || key === "MediaTrackPrevious" || keyCode === 177) {
      event.preventDefault();
      transportPress("prev");
      queueSkip(-1);
      return;
    }

    if (document.querySelector("modal-dialog[open]")) return;

    if (is("Space") || key === " " || keyCode === 32) {
      const target = event.target;
      if (
        isEditingTarget(target) ||
        (target instanceof Element && target.closest("button, a, [role='button'], [role='slider']"))
      )
        return;
      event.preventDefault();
      event.stopPropagation();
      if (!event.repeat) {
        transportPress("toggle");
        togglePlayback();
      }
      return;
    }

    if (
      !isEditingTarget(event.target) &&
      !isEditingTarget(document.activeElement) &&
      is("KeyQ") &&
      !event.repeat &&
      event.altKey &&
      !event.ctrlKey &&
      !event.metaKey &&
      !event.shiftKey
    ) {
      if (!dive.hidden && dive.toggleQueueHidden()) event.preventDefault();
      return;
    }

    if (
      !isEditingTarget(event.target) &&
      !isEditingTarget(document.activeElement) &&
      event.altKey &&
      !event.ctrlKey &&
      !event.metaKey &&
      (is("KeyF") || key === "f" || key === "F" || keyCode === 70)
    ) {
      if (!currentTrack) return;
      event.preventDefault();
      if (!event.repeat) {
        animatePress(likeButton());
        nowPlaying.toggleDislike();
      }
      return;
    }

    if (
      isEditingTarget(event.target) ||
      isEditingTarget(document.activeElement) ||
      event.ctrlKey ||
      event.metaKey ||
      event.altKey
    ) {
      return;
    }

    if (
      (key.startsWith("Arrow") || (keyCode >= 37 && keyCode <= 40)) &&
      event.target instanceof Element &&
      event.target.closest("[role='slider']")
    )
      return;

    if (
      is("KeyQ") &&
      !event.repeat &&
      !event.ctrlKey &&
      !event.metaKey &&
      !event.altKey &&
      !event.shiftKey
    ) {
      if (!dive.hidden && dive.toggleQueue()) event.preventDefault();
    } else if (is("ArrowLeft") || key === "ArrowLeft" || keyCode === 37) {
      event.preventDefault();
      transportPress("prev");
      queueSkip(-1);
    } else if (is("ArrowRight") || key === "ArrowRight" || keyCode === 39) {
      event.preventDefault();
      transportPress("next");
      queueSkip(1);
    } else if (is("KeyM") || key === "m" || key === "M" || keyCode === 77) {
      event.preventDefault();
      animatePress(volume.querySelector<HTMLElement>(".volume__button"));
      (volume as VolumeControl).toggleMute();
    } else if (
      is("KeyW", "ArrowUp") ||
      key === "w" ||
      key === "W" ||
      key === "ArrowUp" ||
      keyCode === 38
    ) {
      event.preventDefault();
      if (activeTab === "settings") stepScroll(settingsView, -1);
      else if (!dive.scrollExpandedQueue(-1)) adjustVolume(0.05);
    } else if (
      is("KeyS", "ArrowDown") ||
      key === "s" ||
      key === "S" ||
      key === "ArrowDown" ||
      keyCode === 40
    ) {
      event.preventDefault();
      if (activeTab === "settings") stepScroll(settingsView, 1);
      else if (!dive.scrollExpandedQueue(1)) adjustVolume(-0.05);
    } else if (is("KeyA") || key === "a" || key === "A" || keyCode === 65) {
      event.preventDefault();
      if (dive.isQueueExpanded) {
        transportPress("prev");
        queueSkip(-1);
      } else {
        seekBy(-5000);
      }
    } else if (is("KeyD") || key === "d" || key === "D" || keyCode === 68) {
      event.preventDefault();
      if (dive.isQueueExpanded) {
        transportPress("next");
        queueSkip(1);
      } else {
        seekBy(5000);
      }
    } else if (is("KeyJ") || key === "j" || key === "J" || keyCode === 74) {
      event.preventDefault();
      seekBy(-10000);
    } else if (is("KeyL") || key === "l" || key === "L" || keyCode === 76) {
      event.preventDefault();
      seekBy(10000);
    } else if (is("KeyK") || key === "k" || key === "K" || keyCode === 75) {
      event.preventDefault();
      if (!event.repeat) {
        transportPress("toggle");
        togglePlayback();
      }
    } else if (is("KeyF") || key === "f" || key === "F" || keyCode === 70) {
      if (!currentTrack) return;
      event.preventDefault();
      animatePress(likeButton());
      likeButton()?.click();
    } else if (
      is("KeyR") &&
      !event.repeat &&
      !event.ctrlKey &&
      !event.metaKey &&
      !event.altKey &&
      !event.shiftKey
    ) {
      event.preventDefault();
      transport.querySelector<HTMLElement>(".transport-shuffle")?.click();
    } else if (!event.repeat && is("Backquote")) {
      event.preventDefault();
      toggleTab("settings");
    } else if (!event.repeat && /^Digit[1-9]$/.test(code)) {
      const index = Number(code.slice(5)) - 1;
      const tab = primaryTabs[index];
      if (tab && !tab.disabled) {
        event.preventDefault();
        toggleTab(tab.id);
      }
    }
  };
  window.addEventListener("keydown", onKeyDown, true);
  try {
    const lastSeenKey = "bezdna:lastSeenVersion";
    const lastSeen = localStorage.getItem(lastSeenKey);
    const hasExistingProfile = lastSeen !== null || localStorage.length > 0;
    if (lastSeen !== APP_VERSION) {
      localStorage.setItem(lastSeenKey, APP_VERSION);
      if (hasExistingProfile) {
        requestAnimationFrame(() => openChangelogModal(lastSeen));
      }
    }
  } catch {
    // Ignore storage failures.
  }
  const firstLaunchKey = "bezdna:firstLaunchDone";
  const isFirstLaunch = (() => {
    try {
      return localStorage.getItem(firstLaunchKey) !== "1";
    } catch {
      return false;
    }
  })();

  window.setTimeout(() => {
    void (async () => {
      const updateShown = await checkForUpdates();
      if (!isFirstLaunch) return;
      try {
        localStorage.setItem(firstLaunchKey, "1");
      } catch {
        // Ignore storage failures.
      }
      const openOnboardingYandex = (): void => {
        void player
          .yandexAuthStatus()
          .then((status) => {
            if (status.status !== "connected" && !document.querySelector("modal-dialog[open]")) {
              openYandexModal(() => {});
            }
          })
          .catch(() => {});
      };
      if (updateShown) {
        const updateModal = document.querySelector("update-modal");
        if (updateModal) {
          updateModal.addEventListener("modal-close", () => openOnboardingYandex(), { once: true });
          return;
        }
      }
      openOnboardingYandex();
    })();
  }, 2500);
  window.addEventListener("keydown", (event) => {
    if (
      event.key === "Escape" &&
      !event.defaultPrevented &&
      !event.repeat &&
      activeTab === "settings" &&
      !document.querySelector("modal-dialog[open]")
    ) {
      event.preventDefault();
      setTab("dive");
      return;
    }
    if (
      event.key === "Escape" &&
      !event.defaultPrevented &&
      document.activeElement instanceof HTMLElement
    ) {
      document.activeElement.blur();
    }
  });

  const initPlaybackQueue = async (): Promise<void> => {
    try {
      let state = await queueExecutor.read();
      if (
        state.revision === 0 &&
        state.entries.length === 0 &&
        state.current_index === null &&
        saved &&
        saved.queue.length > 0
      ) {
        const importedEntries = saved.queue.map((track) =>
          makeEntry(
            track,
            track.dive_generated ? "dive" : "manual",
            track.dive_entry_id || crypto.randomUUID(),
          ),
        );
        const initialIndex =
          saved.queueIndex >= 0 && saved.queueIndex < importedEntries.length
            ? saved.queueIndex
            : importedEntries.length > 0
              ? 0
              : null;
        historyIds = saved.history
          .map((idx) => importedEntries[idx]?.id ?? null)
          .filter((id): id is string => id !== null);
        state = await queueExecutor.execute(
          restoreInitialQueue({
            entries: importedEntries,
            current_index: initialIndex,
            exclusions: [],
          }),
        );
      }
      applyConfirmedState(state);
      const confirmedTrack = queueIndex >= 0 ? (queue[queueIndex] ?? null) : null;
      if (confirmedTrack) {
        if (confirmedTrack.id !== currentTrack?.id) {
          lastPositionMs = 0;
          lastSavedPositionMs = 0;
        }
        currentTrack = confirmedTrack;
        pendingRestorePlay = true;
        setNowPlaying(currentTrack);
        lastPositionMs = Math.max(0, Math.min(lastPositionMs, currentTrack.duration_ms));
        lastSavedPositionMs = lastPositionMs;
        progress.setAttribute("duration", String(Math.round(currentTrack.duration_ms / 1000)));
        progress.setAttribute("position", String(Math.round(lastPositionMs / 1000)));
        searchView.setActiveTrackId(currentTrack.id);
        searchView.setPlaybackState(currentTrack, false);
      } else {
        currentTrack = null;
        pendingRestorePlay = false;
        lastPositionMs = 0;
        lastSavedPositionMs = 0;
        clearNowPlaying();
      }
      syncDiveQueue();
      dive.setPosition(lastPositionMs);
      saveSession();
    } catch (error) {
      console.error("failed to initialize playback queue", error);
    }
  };
  const queueReady = initPlaybackQueue();

  transport.addEventListener("transport-shuffle", () => {
    if (isRadioQueue) return;
    void queueExecutor
      .execute(shuffleUpcomingEntries())
      .then((confirmed) => {
        applyConfirmedState(confirmed);
        prefetchedForIndex = -1;
        prefetchNext();
        syncDiveQueue();
        dive.showQueueNotification(t("queueShuffled"), "shuffle");
        saveSession();
      })
      .catch((error) => console.error("shuffle failed", error));
  });

  transport.addEventListener("transport-repeat", (event) => {
    repeat = (event as CustomEvent<{ active: boolean }>).detail.active;
    dive.showQueueNotification(t(repeat ? "repeatOn" : "repeatOff"), "repeat");
    saveSession();
  });

  const triggerDiveActivationGlint = (): void => {
    if (
      document.documentElement.hasAttribute("data-no-glint") ||
      window.matchMedia("(prefers-reduced-motion: reduce)").matches
    )
      return;
    document
      .querySelectorAll(".dive-activation-glint, .dive-screen-glint")
      .forEach((glint) => glint.remove());
    for (const className of ["dive-activation-glint", "dive-screen-glint"]) {
      const glint = document.createElement("div");
      glint.className = className;
      glint.setAttribute("aria-hidden", "true");
      glint.addEventListener("animationend", () => glint.remove(), { once: true });
      document.body.appendChild(glint);
    }
  };
  const applyDiveState = (state: { state: string }): void => {
    diveEnabled = state.state !== "disabled";
    if (!diveEnabled) invalidateDivePending(true);
    tabButtons.get("dive")?.toggleAttribute("toggled", diveEnabled);
    settingsView.setDiveState(diveEnabled);
    renderDiveQueue(queueIndex);
  };
  let diveTogglePending = false;
  void queueReady
    .then(() => player.diveGetState())
    .then(async (state) => {
      applyDiveState(state);
      if (diveEnabled && currentTrack) {
        await player
          .diveRestoreAnchor(currentTrack)
          .catch((error) => console.error("failed to restore Dive anchor", error));
        prepareDiveTrack(false, true);
      } else if (diveEnabled) prepareDiveTrack();
    })
    .catch(() => {});
  settingsView.addEventListener("dive-changed", (event) => {
    if (diveTogglePending) return;
    diveTogglePending = true;
    const wasEnabled = diveEnabled;
    const nextEnabled = (event as CustomEvent<{ enabled: boolean }>).detail.enabled;
    tabButtons.get("dive")?.toggleAttribute("toggled", nextEnabled);
    if (!wasEnabled && nextEnabled) triggerDiveActivationGlint();
    invalidateDivePending(!nextEnabled);
    diveEmptyResult.clear();
    const request = nextEnabled ? player.diveEnable(currentTrack) : player.diveDisable();
    void request
      .then((state) => {
        applyDiveState(state);
        if (state.state === "error") dive.showQueueNotification(t("diveError"), "trash");
        else {
          dive.showQueueNotification(
            t(diveEnabled ? "diveOn" : "diveOff"),
            diveEnabled ? "dive_on" : "dive_off",
          );
          if (diveEnabled && (!currentTrack || lastStatus === "ended")) prepareDiveTrack();
          else if (diveEnabled) prepareDiveTrack(false, true);
        }
      })
      .catch(async () => {
        dive.showQueueNotification(t("diveError"), "trash");
        try {
          applyDiveState(await player.diveGetState());
        } catch {
          tabButtons.get("dive")?.toggleAttribute("toggled", wasEnabled);
          settingsView.setDiveState(wasEnabled);
        }
      })
      .finally(() => {
        diveTogglePending = false;
        settingsView.setDiveState(diveEnabled);
      });
  });

  progress.addEventListener("track-seek", (event) => {
    const detail = (event as CustomEvent<{ positionMs: number }>).detail;
    dive.notifySeek(detail.positionMs - lastPositionMs, detail.positionMs);
    // Seeking resets wall-clock baseline so jumping forward never inflates actual listening time
    flushListeningTime();
    if (lastStatus === "playing") {
      playTickWallMs = performance.now();
    }
    lastPositionMs = detail.positionMs;
    dive.setPosition(lastPositionMs);
    progress.setAttribute("position", String(Math.round(detail.positionMs / 1000)));
    saveSession();
    if (!(pendingRestorePlay && lastStatus === "idle")) {
      void player.seek(detail.positionMs);
    }
  });

  volume.addEventListener("volume-change", (event) => {
    const detail = (event as CustomEvent<{ volume: number }>).detail;
    currentVolume = detail.volume;
    currentMuted = detail.volume <= 0;
    dive.showQueueNotification(
      currentMuted ? t("muted") : t("volume", { value: Math.round(detail.volume * 100) }),
      currentMuted ? "volume_mute" : "volume",
    );
    saveSession();
    void player.setVolume(detail.volume);
  });

  volume.addEventListener("volume-toggle", (event) => {
    const detail = (event as CustomEvent<{ muted: boolean; volume: number }>).detail;
    currentMuted = detail.muted;
    if (!detail.muted && detail.volume > 0) {
      currentVolume = detail.volume;
    }
    dive.showQueueNotification(
      currentMuted ? t("muted") : t("volume", { value: Math.round(currentVolume * 100) }),
      currentMuted ? "volume_mute" : "volume",
    );
    saveSession();
    void player.setVolume(detail.muted ? 0 : currentVolume);
  });

  void player.setVolume(currentMuted ? 0 : currentVolume).catch(() => {});
  void player
    .radioSnapshot()
    .then((snap) => exploreView.setSnapshot(snap))
    .catch(() => {});

  const unlistenReveal = initRevealOutline();
  const unlistenDiveRecovered = onDiveRecovered(() => {
    diveEmptyResult.clear();
    prepareDiveTrack(false, true, true);
  });
  const unlistenPlaybackQueue = onPlaybackQueueUpdated((state) => {
    if (state.revision <= playbackState.revision) return;
    const stableNavigation = preservesNavigationIndices(playbackState, state);
    if (!stableNavigation) {
      prefetchedForIndex = -1;
      prefetchedTarget = "";
    }
    if (managedDivePreload && !state.entries.some((entry) => entry.id === managedDivePreload)) {
      managedDivePreload = null;
    }
    applyConfirmedState(state);
    if (pendingSkip && stableNavigation) renderDiveQueue(pendingSkip.index);
    else syncDiveQueue();
    if (!pendingNavigationId) prefetchNext();
    if (
      diveEnabled &&
      activePlaySeq !== 0 &&
      !pendingNavigationId &&
      !pendingSkip &&
      nextIndex(false) < 0
    ) {
      prepareDiveTrack(false, true);
    }
  });
  const unlistenRadio = onRadioUpdated((snap) => {
    applyRadioSnapshot(snap, false);
  });

  const unlistenPeaks = onPlayerPeaks((peaks) => {
    if (!isVisualVisible()) return;
    cover.setPeaks(peaks);
    dive.setPeaks(peaks);
    searchView.setPeaks(peaks);
    transport.setPeaks(peaks);
    gradientCanvas.setPeaks(peaks);
  });

  let visualState: PlayerState | null = null;
  const renderPlayerState = (state: PlayerState): void => {
    progress.setAttribute("position", String(Math.round(lastPositionMs / 1000)));
    progress.toggleAttribute("loading", state.status === "loading");
    progress.setAttribute("duration", String(Math.round(state.duration_ms / 1000)));
    document.body.dataset.playing = isPlaying ? "true" : "false";
    transport.toggleAttribute("playing", isPlaying);
    cover.setAttribute("playing", isPlaying ? "true" : "false");
    dive.setPlaying(isPlaying);
    gradientCanvas.setPlaying(isPlaying);
  };

  const unlistenVisibility = watchVisualVisibility(document, (visible) => {
    document.documentElement.toggleAttribute("data-visual-hidden", !visible);
    cover.setVisualVisible(visible);
    if (visible && visualState) renderPlayerState(visualState);
  });

  const unlistenState = onPlayerState((state) => {
    if (state.play_seq !== activePlaySeq) {
      if (
        activePlaySeq === 0 &&
        pendingRestorePlay &&
        state.play_seq > 0 &&
        (state.status === "playing" || state.status === "paused" || state.status === "loading")
      ) {
        activePlaySeq = state.play_seq;
        pendingRestorePlay = false;
      } else {
        return;
      }
    }
    if (pendingRestoreSeekMs !== null && state.status === "playing") {
      const seekTarget = pendingRestoreSeekMs;
      pendingRestoreSeekMs = null;
      lastPositionMs = seekTarget;
      void player.seek(seekTarget);
    } else if (pendingRestoreSeekMs === null) {
      lastPositionMs = state.position_ms;
    }
    if (!pendingSkip) dive.setPosition(lastPositionMs);

    if (
      (state.status === "playing" && Math.abs(lastPositionMs - lastSavedPositionMs) >= 1000) ||
      ((state.status === "paused" || state.status === "ended") && lastStatus !== state.status)
    ) {
      saveSession();
    }

    const loading = state.status === "loading";
    const playing = state.status === "playing";
    const firstPlayingForSequence = playing && state.play_seq !== loggedPlaySeq;
    if (playing && currentTrack && state.play_seq !== loggedPlaySeq) {
      loggedPlaySeq = state.play_seq;
      currentPlaybackId ??= crypto.randomUUID();
      const timing = activeTransition;
      activeTransition = null;
      const playingAt = performance.now();
      const correlation = {
        play_seq: state.play_seq,
        playback_id: currentPlaybackId,
        playback_entry_id: currentPlaybackEntryId,
      };
      if (timing) {
        const fields = {
          ...correlation,
          origin: timing.origin,
          recommendation_wait_ms: timing.recommendationWaitMs ?? null,
          navigation_ms: (timing.transactionAt ?? timing.inputAt) - timing.inputAt,
          queue_ms:
            timing.transactionAt !== undefined && timing.transactionDoneAt !== undefined
              ? timing.transactionDoneAt - timing.transactionAt
              : null,
          frontend_dispatch_ms: timing.submittedAt - (timing.transactionDoneAt ?? timing.inputAt),
          invoke_to_playing_ms: playingAt - timing.submittedAt,
          input_to_playing_ms: playingAt - timing.inputAt,
        };
        recordPlaybackTiming("playing", fields);
        if (tracePlaybackTransitions) console.info("[playback-latency]", fields);
      }
      const observedTrack = currentTrack;
      playbackFeedback = playbackFeedback
        .then(() =>
          player.divePlaybackStart(
            observedTrack,
            correlation.playback_id,
            correlation.playback_entry_id,
          ),
        )
        .then(() => {
          if (!timing) return;
          const fields = {
            ...correlation,
            input_to_confirmed_ms: performance.now() - timing.inputAt,
            playback_start_ipc_ms: performance.now() - playingAt,
          };
          recordPlaybackTiming("playback_start_confirmed", fields);
          if (tracePlaybackTransitions) console.info("[playback-start-confirmed]", fields);
        })
        .catch((error) => {
          recordPlaybackTiming("playback_start_failed", correlation);
          console.error("playback event failed", error);
        });
      console.log("Now playing", {
        track: { id: currentTrack.id, title: currentTrack.title, artist: currentTrack.artist },
        queue: isRadioQueue
          ? (radioSnapshot?.mode ?? { mode: "radio" })
          : { name: null, type: "queue" },
        queueIndex,
        tracks: queue.map(({ id, title, artist }) => ({ id, title, artist })),
      });
    }
    if (!loading) {
      isPlaying = playing;
    }
    searchView.setPlaybackState(currentTrack, isPlaying, loading);
    if (typeof state.status === "object" && state.status !== null && "error" in state.status) {
      const errMsg = String(state.status.error);
      currentTrackFailed = true;
      flushListeningTime();
      transport.toggleAttribute("error", true);
      transport.setAttribute("error-message", errMsg);
      if (currentTrack) {
        skipUnavailableRadioTrack(currentTrack.id, errMsg);
      }
    }

    if (playing) {
      consecutiveRadioSkips = 0;
      if (playTickWallMs === null) {
        playTickWallMs = performance.now();
      }
    } else {
      flushListeningTime();
    }

    visualState = state;
    if (isVisualVisible()) renderPlayerState(state);
    if (playing && (lastStatus !== "playing" || firstPlayingForSequence)) {
      prefetchNext();
      prepareDiveTrack(false, true);
    }

    if (
      !(skipTimer && pendingSkip?.index !== queueIndex) &&
      playing &&
      currentTrack &&
      queue.length > 0 &&
      crossfadeTriggeredForId !== currentTrack.id &&
      state.duration_ms >= CROSSFADE_MIN_TRACK_MS
    ) {
      const remainingMs = state.duration_ms - state.position_ms;
      if (remainingMs <= CROSSFADE_MS + 125) {
        const targetIdx = repeat ? queueIndex : nextIndex(false);
        if (targetIdx >= 0) {
          crossfadeTriggeredForId = currentTrack.id;
          submitCurrentListen(false, currentTrackFailed);
          void playAtIndex(targetIdx, !repeat, CROSSFADE_MS, 0, true);
        }
      }
    }

    if (
      !(skipTimer && pendingSkip?.index !== queueIndex) &&
      state.status === "ended" &&
      lastStatus !== "ended" &&
      queue.length > 0
    ) {
      submitCurrentListen(false, currentTrackFailed);
      if (repeat) {
        void playAtIndex(queueIndex, false, undefined, 0, true);
      } else {
        if (nextIndex(false) < 0 && diveEnabled) prepareDiveTrack(true, false, true);
        else playNext(false, false, true);
      }
    }
    lastStatus = state.status;
  });

  const onBeforeUnload = (): void => {
    saveSession();
  };
  window.addEventListener("beforeunload", onBeforeUnload);

  import.meta.hot?.dispose(() => {
    if (genreTimer !== null) window.clearTimeout(genreTimer);
    if (skipTimer) window.clearTimeout(skipTimer);
    window.removeEventListener("beforeunload", onBeforeUnload);
    window.removeEventListener("keydown", onKeyDown, true);
    unlistenReveal();
    unlistenDiveRecovered();
    unlistenPlaybackQueue();
    unlistenVisibility();
    unlistenRadio();
    unlistenPeaks();
    unlistenState();
    if (coverObjectUrl) {
      URL.revokeObjectURL(coverObjectUrl);
      coverObjectUrl = null;
    }
  });
}
