const STARTUP_SCRIPT_MS = performance.now();
import "./styles/base.css";
import {
  matchesShortcut,
  playbackShortcuts,
  previousTrackShortcuts,
  nextTrackShortcuts,
  shuffleShortcuts,
  repeatShortcuts,
  volumeUpShortcuts,
  showCurrentTrackShortcuts,
  clearQueueShortcuts,
  queueScrollLeftShortcuts,
  queueScrollRightShortcuts,
  queueStartShortcuts,
  queueEndShortcuts,
  toggleQueueShortcuts,
  volumeDownShortcuts,
  muteShortcuts,
  likeShortcuts,
  dislikeShortcuts,
} from "./core/shortcuts";
import { getActionNotification, type ActionContext, type ActionId } from "./core/actions";
import { isHistoryNavigation, SKIP_SETTLE_MS, stepQueuedSkip } from "./core/queue-navigation";
import {
  PlaybackQueueExecutor,
  DiveCompensationError,
  QueueIntentUnavailable,
  type PlaybackEntry,
  type PlaybackState,
  insertEntriesAfterCurrent,
  moveEntryBefore,
  removeEntry,
  replaceQueue,
  restoreInitialQueue,
  preservesNavigationIndices,
  selectEntry,
  shuffleUpcomingEntries,
} from "./core/playback-queue";
import "./views/layout.css";
import { coalesceVolumeRequests, FeedbackRevisions } from "./core/playback-controls";
import { initializeApplicationControls } from "./core/application-controls";
import { checkForUpdates } from "./core/updater";
import { APP_VERSION } from "./core/version";
import { modalState } from "./core/modal-state";
import { createDiveCoordinator } from "./core/dive-coordinator";
import {
  onPlayerState,
  onPlaybackQueueUpdated,
  onDiveRecovered,
  player,
  windowControls,
  type FeedbackType,
  type PlaybackStatus,
  type PlayerState,
  type Track,
} from "./core/ipc";

import { loadSavedSession, saveSessionState, type TabId } from "./core/session-storage";
import { watchVisualVisibility } from "./core/visual-visibility";

void player.startupMark("script_top", STARTUP_SCRIPT_MS);
window.addEventListener("error", (e) => {
  void player.startupMark(`js_error:${e.message}`, performance.now());
});
window.addEventListener("unhandledrejection", (e) => {
  void player.startupMark(`js_rejection:${String(e.reason)}`, performance.now());
});

const DIVE_DEBUG_ENABLED = false;

const recordPlaybackTiming = (stage: string, fields: Record<string, unknown>): void => {
  if (import.meta.env.DEV) {
    void import("./dev/queue-diagnostics").then((diagnostics) =>
      diagnostics.recordPlaybackTiming(stage, fields),
    );
  }
};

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
  const unwatchVisualVisibility = watchVisualVisibility(document, (visible) => {
    document.documentElement.toggleAttribute("data-visual-hidden", !visible);
  });
  const applicationControls = initializeApplicationControls();
  const tracePlaybackTransitions = playbackLatencyEnabled();
  const saved = loadSavedSession();
  const layout = document.createElement("div");
  layout.className = "layout";

  const main = document.createElement("div");
  main.className = "main";
  const searchView = applicationControls.search;
  const settingsView = applicationControls.settings;

  const meta = applicationControls.metadata;
  const dive = applicationControls.dive;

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
  let sessionQueueInitialized = false;
  let queueHydrationState: "loading" | "ready" | "error" = "loading";
  let currentTrack: Track | null = saved?.track ?? null;
  let queue: Track[] = [];
  let queueIndex = -1;
  let historyIds = saved?.historyIds ?? [];
  let queueIndicesById = new Map<string, number>();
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
    id ? (queueIndicesById.get(id) ?? -1) : -1;
  const computeHistoryIndices = (): number[] =>
    historyIds.map((id) => indexForEntryId(id)).filter((idx) => idx >= 0);
  const setHistoryFromIndices = (indices: number[]): void => {
    historyIds = indices.map((idx) => entryIdAt(idx)).filter((id): id is string => id !== null);
  };
  let refreshDock = (_shuffle = false): void => {};
  const applyConfirmedState = (state: PlaybackState, shuffle = false): void => {
    if (state.revision < playbackState.revision) return;
    const previous = DIVE_DEBUG_ENABLED
      ? {
          currentIndex: queueIndex,
          queueLength: queue.length,
          revision: playbackState.revision,
          currentTitle: currentTrack?.title ?? null,
        }
      : undefined;
    playbackState = state;
    queueIndicesById = new Map<string, number>();
    queue = state.entries.map((entry, index) => {
      queueIndicesById.set(entry.id, index);
      if (entry.origin === "dive") {
        entry.track.dive_generated = true;
        entry.track.dive_entry_id = entry.id;
      }
      return entry.track;
    });
    queueIndex = state.current_index ?? -1;
    refreshDock(shuffle);
    historyIds = historyIds.filter((id) => queueIndicesById.has(id));
    for (const id of forwardHistory) if (!queueIndicesById.has(id)) forwardHistory.delete(id);
    if (historyIds.length > 100) historyIds = historyIds.slice(-100);
    if (DIVE_DEBUG_ENABLED) {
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
    }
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
  let managedDivePreload: string | null = null;
  let diveCoordinator!: ReturnType<typeof createDiveCoordinator>;
  const invalidateDivePending = (clearLoading = false): void =>
    diveCoordinator?.invalidatePending(clearLoading);
  const prepareDiveTrack = (autoplay = false, preloadOnly = false, retryEmpty = false): void =>
    diveCoordinator.prepare(autoplay, preloadOnly, retryEmpty);
  let diveSeedReady: Promise<boolean> = Promise.resolve(true);
  let currentPlaybackId: string | null = null;
  let currentPlaybackEntryId: string | null = null;
  let playbackFeedback = Promise.resolve();
  let prefetchedForIndex = -1;
  let prefetchedTarget = "";
  let prefetchRequestedAt = 0;
  let prefetchRetriedTarget = "";
  let prefetchRetryCount = 0;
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
  let actualListenedMs = 0;
  let playTickWallMs: number | null = null;
  let currentTrackFailed = false;

  const saveSession = (): void => {
    // Keep the legacy snapshot intact until SQLite has been read or the queue imported.
    if (!sessionQueueInitialized) return;
    lastSavedPositionMs = lastPositionMs;
    saveSessionState({
      track: currentTrack,
      entryId:
        currentPlaybackEntryId ??
        (queue[queueIndex]?.id === currentTrack?.id ? entryIdAt(queueIndex) : null),
      historyIds,
      positionMs: lastPositionMs,
      repeat,
      activeTab,
      volume: currentVolume,
      muted: currentMuted,
    });
  };

  const syncDiveQueue = (): void => {
    cancelQueuedSkip();
    renderDiveQueue(queueIndex);
  };

  let previousTab: TabId | null = null;
  const nowPlaying = applicationControls.feedback;
  const setTab = (nextId: TabId): void => {
    const resolvedId: TabId = nextId;
    if (resolvedId !== activeTab) {
      previousTab = activeTab;
    }
    activeTab = resolvedId;
    dive.setQueueOnly(resolvedId !== "dive");
    settingsView.hidden = resolvedId !== "settings";
    searchView.hidden = resolvedId === "settings";
    if (searchView.hidden) searchView.closeSearch();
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

  setTab(activeTab);

  nowPlaying.addEventListener("open-dive", () => {
    setTab("dive");
  });
  const transport = applicationControls.transport;
  const progress = applicationControls.progress;
  const volume = applicationControls.volume;
  volume.setAttribute("volume", String(currentVolume));
  volume.toggleAttribute("muted", currentMuted);

  const dock = document.createElement("div");
  dock.className = "dock-placeholder translucent-blur";
  layout.append(main, dock);
  app.replaceChildren(layout);
  void player.startupMark("script_start", STARTUP_SCRIPT_MS);
  void player.startupMark("shell_mounted", performance.now());
  let benchFirstPaintDone = false;
  let benchDiveDone = false;
  const maybeFinishBench = (): void => {
    if (benchFirstPaintDone && benchDiveDone) {
      void player.startupMark("bench_done", performance.now());
    }
  };
  requestAnimationFrame(() => {
    requestAnimationFrame(() => {
      void player.startupMark("first_paint", performance.now());
      benchFirstPaintDone = true;
      maybeFinishBench();
    });
  });
  let disposeTitlebar = (): void => {};
  let titlebarDisposed = false;
  if (import.meta.env.DEV) {
    void import("./dev/titlebar").then(() => {
      if (!titlebarDisposed) app.prepend(document.createElement("window-titlebar"));
    });
  } else {
    void import("./modules/window-titlebar").then(({ mountWindowTitlebar }) => {
      if (!titlebarDisposed) disposeTitlebar = mountWindowTitlebar(app);
    });
  }
  let trackContextRequestId = 0;
  let genreTimer: number | null = null;

  const syncWindowTitle = (track: Track | null): void => {
    const title = track
      ? track.artist
        ? `${track.artist} — ${track.title}`
        : track.title
      : "Bezdna";
    void windowControls.setTitle(title).catch(() => {});
  };

  const clearNowPlaying = (): void => {
    refreshDock();
    syncWindowTitle(null);
    window.clearTimeout(volumeSaveTimer);
    if (genreTimer !== null) window.clearTimeout(genreTimer);
    genreTimer = null;
    ++trackContextRequestId;
    nowPlaying.setState("none");
    progress.setAttribute("position", "0");
    progress.setAttribute("duration", "0");
    progress.toggleAttribute("loading", false);
    dockPlayback?.updateSeek(0, 0, false);
    transport.toggleAttribute("playing", false);
    transport.toggleAttribute("error", false);
    transport.removeAttribute("error-message");
    searchView.setActiveTrackId(null);
    searchView.setPlaybackState(null, false);
  };

  const explicitStateOverride = new Map<string, "liked" | "disliked" | "none">();
  const feedbackRevisions = new FeedbackRevisions();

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
    const listened = Math.round(actualListenedMs);
    const playbackId = currentPlaybackId;
    actualListenedMs = 0;
    const payload = {
      track: currentTrack,
      playbackId,
      trackId: currentTrack.id,
      artist: currentTrack.artist,
      title: currentTrack.title,
      recordingMbid: currentTrack.recording_mbid ?? null,
      artistMbid: null,
      tags: [...new Set([...(currentTrack.genres ?? []), ...(currentTrack.tags ?? [])])],
      actualListenedMs: listened,
      durationMs: currentTrack.duration_ms,
      wasIntentionalSkip,
      isTechnicalFailure,
      radioMode: currentTrack.dive_generated ? "dive" : undefined,
      discoveryTier: undefined,
      popularityTier: null,
      wasDiscovery: false,
    };
    playbackFeedback = playbackFeedback
      .then(() => player.recordListen(payload))
      .catch((error) => console.error("listening event failed", error));
  };

  const setNowPlaying = (track: Track): void => {
    refreshDock();
    syncWindowTitle(track);
    nowPlaying.setState("none");
    const requestId = ++trackContextRequestId;
    const isCurrentGenreRequest = (): boolean =>
      requestId === trackContextRequestId && currentTrack === track;
    const hasListenBrainzToken = player
      .getRecommendationSettings()
      .then((settings) => settings.has_optional_token)
      .catch(() => false);
    void player
      .getTrackExplicitState(track.artist, track.title)
      .then((st) => {
        if (currentTrack?.id === track.id) {
          const state =
            explicitStateOverride.get(track.id) ??
            (st === "liked" || st === "disliked" ? st : "none");
          nowPlaying.setState(state);
        }
      })
      .catch(() => {});

    window.clearTimeout(volumeSaveTimer);
    if (genreTimer !== null) window.clearTimeout(genreTimer);
    genreTimer = window.setTimeout(
      () => {
        genreTimer = null;
        if (requestId !== trackContextRequestId) return;
        const requestTrackId = track.id;
        const requestPlaybackId = currentPlaybackId;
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
                tags: track.tags ?? [],
                recordingMbid: track.recording_mbid ?? null,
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
            if (!isCurrentGenreRequest()) return;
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
              diveTrackPending: diveCoordinator.isPending(),
            });
          })
          .catch(() => {});
      },
      track.dive_generated ? 0 : GENRE_ENRICHMENT_DEBOUNCE_MS,
    );
  };

  const prefetchNext = (): void => {
    if (queue.length === 0 || queueIndex < 0) return;
    const candidateIndex = repeat ? queueIndex : nextIndex(false);
    const candidate = queue[candidateIndex];
    if (!candidate) return;
    const candidateEntryId = entryIdAt(candidateIndex);
    const currentEntryId = entryIdAt(queueIndex);
    if (!candidateEntryId || !currentEntryId) return;
    const target = `${candidateEntryId}:${candidate.id}`;
    if (
      prefetchedForIndex === queueIndex &&
      prefetchedTarget === target &&
      performance.now() - prefetchRequestedAt < 45_000
    )
      return;
    if (candidate.playable === false) {
      return;
    }
    prefetchedForIndex = queueIndex;
    prefetchedTarget = target;
    prefetchRequestedAt = performance.now();
    const requestedIndex = queueIndex;
    void player
      .prefetchTrack(candidate.id, candidateEntryId, currentEntryId)
      .then((status) => {
        if (prefetchedTarget !== target || prefetchedForIndex !== requestedIndex) return;
        if (status === "deferred" || status === "superseded") {
          prefetchedForIndex = -1;
          if (status === "deferred" && isPlaying) {
            if (prefetchRetriedTarget !== target) {
              prefetchRetriedTarget = target;
              prefetchRetryCount = 0;
            }
            if (prefetchRetryCount < 8) {
              prefetchRetryCount += 1;
              window.setTimeout(prefetchNext, 500);
            }
          }
        }
      })
      .catch(() => {
        if (prefetchedTarget !== target || prefetchedForIndex !== requestedIndex) return;
        prefetchedForIndex = -1;
      });
  };

  const CROSSFADE_MS = 1000;
  const CROSSFADE_MIN_TRACK_MS = 5000;
  let crossfadeTriggeredForId: string | null = null;
  let activePlaySeq = 0;
  let automaticNavigationRequest = 0;
  let waitingForAuthorizedNext = false;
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
    waitingForAuthorizedNext = false;
    const playSeq = ++activePlaySeq;
    const dispatchedNavigation = navigationSequence;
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
    refreshDock();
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
        dockPlayback?.updateSeek(lastPositionMs, track.duration_ms, false);
        refreshDock();
        transport.toggleAttribute("error", true);
        transport.setAttribute("error-message", reason);
        if (reason.includes("queue playback target no longer authorized") && playbackEntryId) {
          if (automatic)
            void advanceAfterRejectedPlayback(playbackEntryId, playSeq, dispatchedNavigation);
          return;
        }
        if (!reason.toLowerCase().includes("network failure")) {
          searchView.markTrackUnavailable(track.id, reason);
        }
      });
    transport.toggleAttribute("playing", true);
    setNowPlaying(track);
    lastPositionMs = initialPositionMs;
    dive.setPosition(initialPositionMs);
    saveSession();
    const hasPrefetchedTarget = Boolean(
      playbackEntryId && prefetchedTarget === `${playbackEntryId}:${track.id}`,
    );
    searchView.setActiveTrackId(track.id);
    searchView.setPlaybackState(track, isPlaying, !hasPrefetchedTarget);
    prefetchedForIndex = -1;
    progress.setAttribute("position", String(Math.round(initialPositionMs / 1000)));
    progress.setAttribute("duration", String(Math.round(track.duration_ms / 1000)));
    if (crossfadeMs <= 0 && !hasPrefetchedTarget) {
      progress.toggleAttribute("loading", true);
      dockPlayback?.updateSeek(lastPositionMs, track.duration_ms, true);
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
    expectedRevision?: number,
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
      diveTrackPending: diveCoordinator.isPending(),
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
      const confirmed = await queueExecutor.execute(
        selectEntry(targetId, automatic ? prevId : undefined, expectedRevision),
      );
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
          diveTrackPending: diveCoordinator.isPending(),
          diveRequest: diveCoordinator.requestId(),
        });
        invalidateDivePending(true);
      }
      syncDiveQueue();
      if (expectedRevision !== undefined && (crossfadeMs ?? 0) > 0)
        submitCurrentListen(false, currentTrackFailed);
      playTrackItem(track, crossfadeMs, initialPositionMs, targetId, automatic, transition);
    } catch (error) {
      if (automatic && error instanceof QueueIntentUnavailable) {
        if (expectedRevision !== undefined && navigationId === navigationSequence && !pendingSkip) {
          pendingNavigationId = null;
          void advanceAuthorizedNext(crossfadeMs);
        }
      } else {
        console.error("playAtIndex failed", error);
      }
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
    for (let i = queueIndex + 1; i < queue.length; i += 1) {
      if (queue[i]?.playable !== false) return i;
    }
    return wrap ? queue.findIndex((track) => track.playable !== false) : -1;
  };

  const advanceAfterRejectedPlayback = async (
    entryId: string,
    playSeq: number,
    navigationId: number,
  ): Promise<void> => {
    try {
      const latest = await queueExecutor.read();
      if (
        activePlaySeq !== playSeq ||
        navigationSequence !== navigationId ||
        pendingSkip ||
        latest.revision < playbackState.revision ||
        latest.entries[latest.current_index ?? -1]?.id !== entryId
      )
        return;
      if (latest.revision > playbackState.revision) {
        applyConfirmedState(latest);
        syncDiveQueue();
      }
      void advanceAuthorizedNext();
    } catch (error) {
      console.error("Queue lookup after rejected playback failed", error);
    }
  };

  const advanceAuthorizedNext = async (crossfadeMs = 0): Promise<void> => {
    const request = ++automaticNavigationRequest;
    const from = entryIdAt(queueIndex);
    const playSeq = activePlaySeq;
    const navigationId = navigationSequence;
    const stillCurrent = (): boolean =>
      request === automaticNavigationRequest &&
      playSeq === activePlaySeq &&
      navigationId === navigationSequence &&
      !pendingNavigationId &&
      !pendingSkip &&
      entryIdAt(queueIndex) === from;
    try {
      const [revision, target] = await player.nextAuthorizedPlayback(from);
      if (!stillCurrent()) return;
      if (revision !== playbackState.revision) {
        const latest = await queueExecutor.read();
        if (
          !stillCurrent() ||
          latest.revision < playbackState.revision ||
          (latest.entries[latest.current_index ?? -1]?.id ?? null) !== from
        )
          return;
        applyConfirmedState(latest);
        syncDiveQueue();
        if (latest.revision !== revision) {
          void advanceAuthorizedNext(crossfadeMs);
          return;
        }
      }
      if (target === null) {
        if (crossfadeMs > 0) return;
        waitingForAuthorizedNext = nextIndex(false) >= 0;
        if (!waitingForAuthorizedNext && diveEnabled) prepareDiveTrack(true, false, true);
        return;
      }
      const index = indexForEntryId(target);
      if (index < 0) return;
      waitingForAuthorizedNext = false;
      void playAtIndex(index, !currentTrackFailed, crossfadeMs, 0, true, undefined, revision);
    } catch (error) {
      if (stillCurrent() && (error as { type?: string } | null)?.type !== "stale_current")
        console.error("Automatic playback lookup failed", error);
    }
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
      diveRequest: diveCoordinator.requestId(),
      managedDivePreload,
    });
    invalidateDivePending(true);
    diveCoordinator.clearEmptyResult();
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
      else if (!diveCoordinator.isPending()) dive.setDiveLoading(false);
    });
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

  diveCoordinator = createDiveCoordinator({
    getActivePlaySeq: () => activePlaySeq,
    getDiveEnabled: () => diveEnabled,
    getPlaybackState: () => playbackState,
    getCurrentTrack: () => currentTrack,
    getQueueLength: () => queue.length,
    getQueueIndex: () => queueIndex,
    getIsPlaying: () => isPlaying,
    getNextIndex: (wrap) => nextIndex(wrap),
    getEntryIdAt: (index) => entryIdAt(index),
    isNavigationBusy: () => Boolean(pendingNavigationId || pendingSkip),
    getManagedDivePreload: () => managedDivePreload,
    setManagedDivePreload: (id) => {
      managedDivePreload = id;
    },
    setDiveLoading: (loading) => dive.setDiveLoading(loading),
    awaitSeedAndFeedback: () =>
      Promise.all([diveSeedReady, playbackFeedback]).then(([ready]) => ready),
    appendDive: (expectedCurrentId, isValid) =>
      queueExecutor.appendDive(expectedCurrentId, isValid, player.diveAppendToPlaybackQueue),
    readQueue: () => queueExecutor.read(),
    applyConfirmedState: (state) => applyConfirmedState(state),
    syncDiveQueue: () => syncDiveQueue(),
    saveSession: () => saveSession(),
    prefetchNext: () => prefetchNext(),
    playNext: () => void advanceAuthorizedNext(),
    onTiming: (waitMs, result, autoplay, request) => {
      recordPlaybackTiming("recommendation_wait", {
        request,
        autoplay,
        wait_ms: waitMs,
        appended: Boolean(result.after),
        failed: Boolean(result.failure),
      });
    },
    debug: (event, data) => diveDebug(event, data),
    handlePreparedEntry: async ({
      request,
      expectedPlaySeq,
      confirmedEntryId,
      diveEntryId,
      track,
      waitStartedAt,
      recommendationWaitMs,
      isStillValid,
      isAutoplayActive,
    }) => {
      const selectPrepared = async (): Promise<boolean> => {
        let selected = false;
        let state: PlaybackState;
        const selectStartedAt = performance.now();
        try {
          state = await queueExecutor.selectDive(
            diveEntryId,
            confirmedEntryId,
            () => isStillValid() && isAutoplayActive(),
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
          if (activePlaySeq === expectedPlaySeq && (!latest || cursor !== entryIdAt(queueIndex))) {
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
      if (isAutoplayActive() && (await selectPrepared())) return;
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
      if (isAutoplayActive()) await selectPrepared();
    },
  });

  const sendTrackFeedback = (
    eventType: FeedbackType,
    syncLiked = true,
    targetTrack = currentTrack,
  ): void => {
    if (!targetTrack) return;
    const revision = syncLiked ? feedbackRevisions.advance(targetTrack.id) : null;
    const contextId = trackContextRequestId;
    const submit = () =>
      player.submitFeedback({
        track: targetTrack ?? undefined,
        playbackId: targetTrack?.id === currentTrack?.id ? currentPlaybackId : null,
        trackId: targetTrack.id,
        artist: targetTrack.artist,
        title: targetTrack.title,
        recordingMbid: null,
        artistMbid: null,
        tags: [],
        eventType,
        discoveryTier: undefined,
        popularityTier: null,
      });
    void (syncLiked ? feedbackRevisions.submit(targetTrack.id, submit) : submit())
      .then((res) => {
        const current =
          currentTrack?.id === targetTrack.id &&
          trackContextRequestId === contextId &&
          (revision === null || feedbackRevisions.isCurrent(targetTrack.id, revision));
        if (syncLiked && current) {
          const state = res.explicit_state;
          nowPlaying.setState(state === "liked" || state === "disliked" ? state : "none");
          if (eventType === "like" || eventType === "unlike") {
            emitActionFeedback("like", { active: state === "liked" });
          } else if (eventType === "dislike" || eventType === "undislike") {
            emitActionFeedback("dislike", { active: state === "disliked" });
          }
        }
        if (
          syncLiked &&
          !current &&
          revision !== null &&
          feedbackRevisions.isCurrent(targetTrack.id, revision)
        ) {
          const state = res.explicit_state;
          explicitStateOverride.set(
            targetTrack.id,
            state === "liked" || state === "disliked" ? state : "none",
          );
          emitActionFeedback(
            eventType === "dislike" || eventType === "undislike" ? "dislike" : "like",
            { active: state === "liked" || state === "disliked" },
          );
        }
        if (!settingsView.hidden) void settingsView.refresh();
        if (eventType === "dislike" && current) {
          const nextIdx = queueIndex + 1;
          if (nextIdx >= 0 && nextIdx < queue.length && queue[nextIdx]?.id !== targetTrack.id) {
            submitCurrentListen(true, currentTrackFailed);
            void playAtIndex(nextIdx, false, undefined, 0, true);
          } else if (diveEnabled) {
            prepareDiveTrack(true);
          }
        }
      })
      .catch((err) => {
        console.error("feedback error", err);
        if (syncLiked) {
          emitActionFeedback(
            eventType === "dislike" || eventType === "undislike" ? "dislike" : "like",
            { error: true },
          );
        }
      });
  };

  searchView.addEventListener("track-enqueue", (event) => {
    const detail = (event as CustomEvent<{ track?: Track; tracks?: Track[]; shuffle?: boolean }>)
      .detail;
    const tracks = (detail.tracks ?? (detail.track ? [detail.track] : [])).filter(
      (track) => track.playable !== false,
    );
    if (!tracks.length) {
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
        notifyTracksAdded(tracks.length);
      })
      .catch((error) => {
        console.error("queue-add failed", error);
        emitActionFeedback("queueAdd", { error: true });
      });
  });

  searchView.addEventListener("track-select", (event) => {
    const detail = (event as CustomEvent<{ track: Track; queue?: Track[] }>).detail;
    if (detail.track.playable === false) return;
    const transition: PlaybackTransition = { origin: "manual", inputAt: performance.now() };
    cancelQueuedSkip();
    if (currentTrack) {
      submitCurrentListen(true, currentTrackFailed);
    }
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
        if (detail.queue) emitActionFeedback("playlistStarted");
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
        resumePlayback();
      }
      return;
    }
    if (currentTrack) {
      submitCurrentListen(true, currentTrackFailed);
    }
    void playAtIndex(detail.index);
  });

  const reorderQueue = async (fromIndex: number, toIndex: number): Promise<void> => {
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
    await queueExecutor
      .execute(moveEntryBefore(fromEntry.id, anchorEntry?.id ?? null))
      .then((confirmed) => {
        applyConfirmedState(confirmed);
        prefetchedForIndex = -1;
        prefetchNext();
        saveSession();
        syncDiveQueue();
        emitActionFeedback("queueReorder");
      })
      .catch((error) => {
        console.error("queue-reorder failed", error);
        emitActionFeedback("queueReorder", { error: true });
      });
  };
  dive.addEventListener("queue-reorder", (event) => {
    const { fromIndex, toIndex } = (event as CustomEvent<{ fromIndex: number; toIndex: number }>)
      .detail;
    void reorderQueue(fromIndex, toIndex);
  });

  dive.addEventListener("queue-clear", () => {
    invalidateDivePending(true);
    managedDivePreload = null;
    if (currentTrack) submitCurrentListen(true, currentTrackFailed);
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
        emitActionFeedback("queueClear");
        saveSession();
      })
      .catch((error) => {
        console.error("queue-clear failed", error);
        emitActionFeedback("queueClear", { error: true });
      });
  });

  const removeQueueEntry = async (index: number): Promise<void> => {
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

    await queueExecutor
      .execute(removeEntry(targetEntry.id))
      .then((confirmed) => {
        applyConfirmedState(confirmed);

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
          notifyTracksRemoved(1);
          return;
        }

        if (removedWasCurrent) {
          prefetchedForIndex = -1;
          syncDiveQueue();
          const current = queue[queueIndex];
          if (current) playTrackItem(current, undefined, 0, entryIdAt(queueIndex) ?? undefined);
          notifyTracksRemoved(1);
          return;
        }

        prefetchedForIndex = -1;
        prefetchNext();
        saveSession();
        syncDiveQueue();
        notifyTracksRemoved(1);
        prepareDiveTrack(false, true);
      })
      .catch((error) => {
        console.error("queue-remove failed", error);
        emitActionFeedback("queueRemove", { error: true });
      });
  };
  dive.addEventListener("queue-remove", (event) => {
    const { index } = (event as CustomEvent<{ index: number }>).detail;
    void removeQueueEntry(index);
  });

  const setTrackLike = (liked: boolean): void => {
    if (currentTrack) {
      explicitStateOverride.set(currentTrack.id, liked ? "liked" : "none");
    }
    if (liked) {
      sendTrackFeedback("like");
    } else {
      sendTrackFeedback("unlike");
    }
  };
  nowPlaying.addEventListener("like-toggle", (event) => {
    setTrackLike((event as CustomEvent<{ liked: boolean }>).detail.liked);
  });

  const setTrackDislike = (disliked: boolean): void => {
    if (!currentTrack) return;
    explicitStateOverride.set(currentTrack.id, disliked ? "disliked" : "none");
    sendTrackFeedback(disliked ? "dislike" : "undislike");
  };
  nowPlaying.addEventListener("dislike-toggle", (event) => {
    setTrackDislike((event as CustomEvent<{ disliked: boolean }>).detail.disliked);
  });

  const toggleTrackFeedback = (dislike: boolean): void => {
    if (!currentTrack) return;
    if (dislike) {
      const disliked = !nowPlaying.hasAttribute("disliked");
      nowPlaying.setDisliked(disliked);
      setTrackDislike(disliked);
    } else if (nowPlaying.hasAttribute("disliked")) {
      nowPlaying.setDisliked(false);
      setTrackDislike(false);
    } else {
      const liked = !nowPlaying.hasAttribute("liked");
      nowPlaying.setLiked(liked);
      setTrackLike(liked);
    }
  };

  settingsView.addEventListener("settings-updated", () => {
    emitActionFeedback("settingsUpdated");
  });

  const resumeRestoredTrack = (): void => {
    if (!currentTrack) return;
    const entryId = entryIdAt(queueIndex);
    playTrackItem(currentTrack, 0, lastPositionMs, entryId ?? undefined, false);
  };

  const cancelAutomaticAdvance = (): void => {
    waitingForAuthorizedNext = false;
    automaticNavigationRequest += 1;
    diveCoordinator.cancelAutoplay();
  };

  const resumePlayback = (): Promise<void> => {
    cancelAutomaticAdvance();
    if (currentTrackFailed && queueIndex >= 0) {
      return playAtIndex(queueIndex, false, 0, lastPositionMs, false);
    }
    if (pendingRestorePlay || currentTrackFailed) {
      resumeRestoredTrack();
      return Promise.resolve();
    }
    return player.resume();
  };

  const pausePlayback = (): void => {
    cancelAutomaticAdvance();
    void player
      .pause()
      .then(() => emitActionFeedback("pause"))
      .catch(() => emitActionFeedback("pause", { error: true }));
  };

  const confirmResumePlayback = (): void => {
    void resumePlayback()
      .then(() => emitActionFeedback("play"))
      .catch(() => emitActionFeedback("play", { error: true }));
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
    if (detail.playing) {
      confirmResumePlayback();
    } else {
      pausePlayback();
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
    if (isPlaying) {
      pausePlayback();
    } else {
      confirmResumePlayback();
    }
  };

  let artwork: ReturnType<typeof import("./modules/main-artwork").mountMainArtwork> | undefined;
  let dockImages: import("./modules/image-resources").ImageResources | undefined;
  let visualsDisposed = false;
  const disposeVisuals = (): void => {
    visualsDisposed = true;
    titlebarDisposed = true;
    disposeTitlebar();
    artwork?.dispose();
    dockPlayback?.dispose();
    dockImages?.dispose();
  };
  let dockPlayback: ReturnType<typeof import("./modules/dock").mountDockPlayback> | undefined;
  let disposeContextMenu = (): void => {};
  let developmentItems: typeof import("./dev/menu-actions").developmentMenuItems = () => [];
  if (import.meta.env.DEV) {
    void import("./dev/menu-actions").then((module) => {
      developmentItems = module.developmentMenuItems;
    });
  }
  {
    void import("./modules/context-menu").then(({ installContextMenu }) => {
      if (visualsDisposed) return;
      disposeContextMenu = installContextMenu(document, {
        track: () => currentTrack,
        feedback: toggleTrackFeedback,
        currentFeedbackState: () =>
          nowPlaying.hasAttribute("liked")
            ? "liked"
            : nowPlaying.hasAttribute("disliked")
              ? "disliked"
              : "none",
        queueFeedbackState: async (id) => {
          const entry = playbackState.entries[indexForEntryId(id)];
          if (!entry) return "none";
          if (entry.track.id === currentTrack?.id)
            return nowPlaying.hasAttribute("liked")
              ? "liked"
              : nowPlaying.hasAttribute("disliked")
                ? "disliked"
                : "none";
          return player.getTrackExplicitState(entry.track.artist, entry.track.title);
        },
        queueRemove: (id) => void removeQueueEntry(indexForEntryId(id)),
        queueCanPlayNext: (id) => {
          const index = indexForEntryId(id);
          return index >= 0 && index !== queueIndex && index !== queueIndex + 1;
        },
        queuePlayNext: (id) => {
          const index = indexForEntryId(id);
          if (index < 0 || index === queueIndex || index === queueIndex + 1) return;
          void reorderQueue(index, index < queueIndex ? queueIndex : queueIndex + 1);
        },
        queueFeedback: (id, dislike) => {
          const entry = playbackState.entries[indexForEntryId(id)];
          if (!entry) return;
          if (entry.track.id === currentTrack?.id) {
            toggleTrackFeedback(dislike);
            return;
          }
          void player
            .getTrackExplicitState(entry.track.artist, entry.track.title)
            .then((state) => {
              if (indexForEntryId(id) < 0) return;
              const eventType = dislike
                ? state === "disliked"
                  ? "undislike"
                  : "dislike"
                : state === "liked"
                  ? "unlike"
                  : "like";
              sendTrackFeedback(eventType, true, entry.track);
            })
            .catch(() => emitActionFeedback(dislike ? "dislike" : "like", { error: true }));
        },
        scroll: (direction) => dockPlayback?.scrollQueue(direction, true),
        notify: (message, error) =>
          dockPlayback?.showNotification({
            message,
            icon: "copy",
            tone: error ? "error" : "success",
          }),
        developmentItems: () =>
          developmentItems((message, error) =>
            dockPlayback?.showNotification({
              message,
              icon: "copy",
              tone: error ? "error" : "success",
            }),
          ),
      });
    });
  }
  const emitActionFeedback = (id: ActionId, context?: ActionContext): void => {
    const payload = getActionNotification(id, context);
    if (payload) dockPlayback?.showNotification(payload);
  };
  const notifyTracksAdded = (count: number): void => {
    dockPlayback?.notifyAdded(count);
  };
  const notifyTracksRemoved = (count = 1): void => {
    dockPlayback?.notifyRemoved(count);
  };
  const notifySeek = (deltaMs: number, positionMs: number): void => {
    dockPlayback?.notifySeek(deltaMs, positionMs);
  };
  let dockQueueRevision = -1;
  let dockQueueIndex = -2;
  const canStartDockPlayback = (): boolean =>
    !playbackQueueUncertain &&
    (Boolean(currentTrack) || queue.some((track) => track.playable !== false) || diveEnabled);
  refreshDock = (shuffle = false): void => {
    const hydrating = queueHydrationState === "loading";
    dockPlayback?.update(isPlaying, canStartDockPlayback(), repeat, currentTrack, hydrating);
    artwork?.update(isPlaying, currentTrack, hydrating);
    if (
      dockPlayback &&
      (dockQueueRevision !== playbackState.revision || dockQueueIndex !== queueIndex)
    ) {
      dockQueueRevision = playbackState.revision;
      dockQueueIndex = queueIndex;
      dockPlayback.updateQueue(playbackState.entries, queueIndex, shuffle);
    }
    dockPlayback?.updateVolume(currentVolume, currentMuted);
    dockPlayback?.updateLike(nowPlaying.hasAttribute("liked"), nowPlaying.hasAttribute("disliked"));
  };
  nowPlaying.addEventListener("change", () => {
    dockPlayback?.updateLike(nowPlaying.hasAttribute("liked"), nowPlaying.hasAttribute("disliked"));
  });
  const toggleDockPlayback = (): void => {
    if (canStartDockPlayback()) togglePlayback();
  };
  {
    void Promise.all([
      import("./modules/application-visuals"),
      import("./modules/image-resources"),
    ]).then(([{ mountDockPlayback, mountMainArtwork }, { ImageResources }]) => {
      if (visualsDisposed) return;
      dockImages = new ImageResources((url) => player.fetchImage(url));
      artwork = mountMainArtwork(main, dockImages);
      dockPlayback = mountDockPlayback(
        dock,
        toggleDockPlayback,
        (direction) => queueSkip(direction),
        () => shuffleQueue(),
        () => toggleRepeat(),
        (positionMs) =>
          progress.dispatchEvent(new CustomEvent("track-seek", { detail: { positionMs } })),
        (id) => {
          const index = indexForEntryId(id);
          const track = queue[index];
          if (track)
            dive.dispatchEvent(new CustomEvent("queue-select", { detail: { index, track } }));
        },
        (id) => removeQueueEntry(indexForEntryId(id)),
        (id, targetId) => reorderQueue(indexForEntryId(id), indexForEntryId(targetId)),
        () => dive.dispatchEvent(new CustomEvent("queue-clear")),
        (value) => {
          updateVolume(value, value <= 0);
        },
        () => volume.toggleMute(),
        dockImages,
        (artistId) => player.searchArtistAvatar(artistId),
        toggleTrackFeedback,
      );
      const initialSeekLoading =
        progress.hasAttribute("loading") || (queueHydrationState === "loading" && !currentTrack);
      progress.toggleAttribute("loading", initialSeekLoading);
      dockPlayback.updateSeek(lastPositionMs, currentTrack?.duration_ms ?? 0, initialSeekLoading);
      refreshDock();
    });
  }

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
      emitActionFeedback("next");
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
    emitActionFeedback(dir === 1 ? "next" : "previous");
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

  let volumeSaveTimer = 0;
  const sendVolume = coalesceVolumeRequests((value) => player.setVolume(value));
  const updateVolume = (value: number, muted: boolean): void => {
    const next = Math.min(1, Math.max(0, value));
    if (next === currentVolume && muted === currentMuted) return;
    currentVolume = next;
    currentMuted = muted;
    volume.setAttribute("volume", String(next));
    volume.toggleAttribute("muted", muted);
    dockPlayback?.updateVolume(next, muted);
    sendVolume(muted ? 0 : next);
    emitActionFeedback("volume", { volume: currentVolume, muted: currentMuted });
    window.clearTimeout(volumeSaveTimer);
    volumeSaveTimer = window.setTimeout(() => {
      volumeSaveTimer = 0;
      saveSession();
    }, 150);
  };
  const adjustVolume = (delta: number): void => {
    dockPlayback?.animateVolume();
    const next = Math.min(1, Math.max(0, currentVolume + delta));
    updateVolume(next, next <= 0);
  };

  const seekBy = (deltaMs: number): void => {
    dockPlayback?.animateSeek();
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
    const delta = next - lastPositionMs;
    lastPositionMs = next;
    dive.setPosition(next);
    void player
      .seek(next)
      .then(() => notifySeek(delta, next))
      .catch(() =>
        emitActionFeedback(deltaMs < 0 ? "seekBackward" : "seekForward", { error: true }),
      );
  };

  const onKeyDown = (event: KeyboardEvent): void => {
    if (
      document.querySelector("bezdna-context-menu[data-floating]:not([data-closing])") &&
      event.key !== "F1"
    )
      return;
    if (
      import.meta.env.DEV &&
      document.documentElement.hasAttribute("data-layout-inspector-active")
    )
      return;
    if (
      !modalState.isOpen &&
      (event.ctrlKey || event.metaKey) &&
      !event.altKey &&
      (event.code === "KeyK" || event.key.toLowerCase() === "k" || event.keyCode === 75) &&
      !event.repeat
    ) {
      event.preventDefault();
      event.stopPropagation();
      if (activeTab === "settings") settingsView.focusSearch();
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
      togglePlayback();
      return;
    }
    if (is("MediaTrackNext") || key === "MediaTrackNext" || keyCode === 176) {
      event.preventDefault();
      queueSkip(1);
      return;
    }
    if (is("MediaTrackPrevious") || key === "MediaTrackPrevious" || keyCode === 177) {
      event.preventDefault();
      queueSkip(-1);
      return;
    }

    if (modalState.isOpen) return;

    if (matchesShortcut(event, playbackShortcuts) || (!event.code && keyCode === 32)) {
      const target = event.target;
      if (
        isEditingTarget(target) ||
        isEditingTarget(document.activeElement) ||
        (code === "Space" &&
          target instanceof Element &&
          target.closest("button, a, [role='button'], [role='slider']"))
      )
        return;
      event.preventDefault();
      event.stopPropagation();
      if (!event.repeat) {
        if (canStartDockPlayback()) dockPlayback?.animatePress();
        toggleDockPlayback();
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
      matchesShortcut(event, dislikeShortcuts)
    ) {
      if (!currentTrack) return;
      event.preventDefault();
      if (!event.repeat) toggleTrackFeedback(true);
      return;
    }

    if (
      dockPlayback &&
      !isEditingTarget(event.target) &&
      !isEditingTarget(document.activeElement) &&
      matchesShortcut(event, clearQueueShortcuts)
    ) {
      event.preventDefault();
      if (!event.repeat) dockPlayback.requestClearQueue();
      return;
    }

    if (
      dockPlayback &&
      !isEditingTarget(event.target) &&
      !isEditingTarget(document.activeElement) &&
      matchesShortcut(event, showCurrentTrackShortcuts)
    ) {
      if (dockPlayback.queueCollapsed) return;
      event.preventDefault();
      if (!event.repeat) dockPlayback.showCurrentTrack();
      return;
    }

    if (
      dockPlayback &&
      !isEditingTarget(event.target) &&
      !isEditingTarget(document.activeElement) &&
      (matchesShortcut(event, queueStartShortcuts) || matchesShortcut(event, queueEndShortcuts))
    ) {
      if (dockPlayback.queueCollapsed) return;
      event.preventDefault();
      if (!event.repeat)
        dockPlayback.scrollQueue(matchesShortcut(event, queueStartShortcuts) ? -1 : 1, true);
      return;
    }

    if (
      dockPlayback &&
      !isEditingTarget(event.target) &&
      !isEditingTarget(document.activeElement) &&
      (matchesShortcut(event, queueScrollLeftShortcuts) ||
        matchesShortcut(event, queueScrollRightShortcuts))
    ) {
      if (dockPlayback.queueCollapsed) return;
      event.preventDefault();
      dockPlayback.scrollQueue(matchesShortcut(event, queueScrollLeftShortcuts) ? -1 : 1);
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

    if (!event.repeat && matchesShortcut(event, toggleQueueShortcuts)) {
      if (dockPlayback) {
        event.preventDefault();
        dockPlayback.toggleQueueVisibility();
      } else if (!dive.hidden && dive.toggleQueue()) event.preventDefault();
    } else if (matchesShortcut(event, previousTrackShortcuts) || (!event.code && keyCode === 37)) {
      event.preventDefault();
      dockPlayback?.animateSkip(-1);
      queueSkip(-1);
    } else if (matchesShortcut(event, nextTrackShortcuts) || (!event.code && keyCode === 39)) {
      event.preventDefault();
      dockPlayback?.animateSkip(1);
      queueSkip(1);
    } else if (matchesShortcut(event, shuffleShortcuts)) {
      event.preventDefault();
      if (!event.repeat && canStartDockPlayback()) {
        dockPlayback?.animateMode("shuffle");
        shuffleQueue();
      }
    } else if (matchesShortcut(event, repeatShortcuts)) {
      event.preventDefault();
      if (!event.repeat && canStartDockPlayback()) {
        dockPlayback?.animateMode("repeat");
        toggleRepeat();
      }
    } else if (matchesShortcut(event, muteShortcuts) || (!event.code && keyCode === 77)) {
      event.preventDefault();
      dockPlayback?.animateMute();
      volume.toggleMute();
    } else if (
      matchesShortcut(event, volumeUpShortcuts) ||
      key === "w" ||
      key === "W" ||
      key === "ArrowUp" ||
      keyCode === 38
    ) {
      event.preventDefault();
      if (activeTab !== "settings") adjustVolume(0.05);
    } else if (
      matchesShortcut(event, volumeDownShortcuts) ||
      key === "s" ||
      key === "S" ||
      key === "ArrowDown" ||
      keyCode === 40
    ) {
      event.preventDefault();
      if (activeTab !== "settings") adjustVolume(-0.05);
    } else if (is("KeyA") || key === "a" || key === "A" || keyCode === 65) {
      event.preventDefault();
      if (dive.isQueueExpanded) {
        queueSkip(-1);
      } else {
        seekBy(-5000);
      }
    } else if (is("KeyD") || key === "d" || key === "D" || keyCode === 68) {
      event.preventDefault();
      if (dive.isQueueExpanded) {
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
    } else if (matchesShortcut(event, likeShortcuts) || (!event.code && keyCode === 70)) {
      if (!currentTrack) return;
      event.preventDefault();
      if (!event.repeat) toggleTrackFeedback(false);
    } else if (!event.repeat && is("Backquote")) {
      event.preventDefault();
      toggleTab("settings");
    } else if (!event.repeat && is("Digit1")) {
      event.preventDefault();
      toggleTab("dive");
    }
  };
  window.addEventListener("keydown", onKeyDown, true);
  try {
    const lastSeenKey = "bezdna:lastSeenVersion";
    const lastSeen = localStorage.getItem(lastSeenKey);
    const hasExistingProfile = lastSeen !== null || localStorage.length > 0;
    if (lastSeen !== APP_VERSION) {
      if (hasExistingProfile) {
        modalState.request("changelog", { lastSeen });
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
      await checkForUpdates();
      if (!isFirstLaunch) return;
      void player
        .yandexAuthStatus()
        .then((status) => {
          if (status.status !== "connected") modalState.request("yandex-onboarding", status);
        })
        .catch(() => {});
    })();
  }, 2500);
  window.addEventListener("keydown", (event) => {
    if (
      event.key === "Escape" &&
      !event.defaultPrevented &&
      !event.repeat &&
      activeTab === "settings" &&
      !modalState.isOpen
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
        if (
          confirmedTrack.id !== currentTrack?.id ||
          (saved?.entryId && saved.entryId !== entryIdAt(queueIndex))
        ) {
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
        refreshDock();
        pendingRestorePlay = false;
        lastPositionMs = 0;
        lastSavedPositionMs = 0;
        clearNowPlaying();
      }
      syncDiveQueue();
      dive.setPosition(lastPositionMs);
      sessionQueueInitialized = true;
      queueHydrationState = "ready";
      if (lastStatus !== "loading") {
        progress.toggleAttribute("loading", false);
        dockPlayback?.updateSeek(lastPositionMs, currentTrack?.duration_ms ?? 0, false);
      }
      refreshDock();
      void player.startupMark("session_restored", performance.now());
      saveSession();
    } catch (error) {
      // Keep sessionQueueInitialized false so saved session data is preserved.
      queueHydrationState = "error";
      progress.toggleAttribute("loading", false);
      dockPlayback?.updateSeek(lastPositionMs, currentTrack?.duration_ms ?? 0, false);
      refreshDock();
      console.error("failed to initialize playback queue", error);
    }
  };
  const queueReady = initPlaybackQueue();

  const shuffleQueue = (): void => {
    void queueExecutor
      .execute(shuffleUpcomingEntries())
      .then((confirmed) => {
        applyConfirmedState(confirmed, true);
        prefetchedForIndex = -1;
        prefetchNext();
        syncDiveQueue();
        emitActionFeedback("shuffle");
        saveSession();
      })
      .catch((error) => {
        console.error("shuffle failed", error);
        emitActionFeedback("shuffle", { error: true });
      });
  };
  transport.addEventListener("transport-shuffle", shuffleQueue);

  const setRepeat = (active: boolean): void => {
    repeat = active;
    prefetchedForIndex = -1;
    prefetchedTarget = "";
    if (isPlaying) prefetchNext();
    refreshDock();
    emitActionFeedback("repeat", { active: repeat });
    saveSession();
  };
  const toggleRepeat = (): void => setRepeat(!repeat);
  transport.addEventListener("transport-repeat", (event) => {
    setRepeat((event as CustomEvent<{ active: boolean }>).detail.active);
  });

  const applyDiveState = (state: { state: string }): void => {
    diveEnabled = state.state !== "disabled";
    refreshDock();
    if (!diveEnabled) invalidateDivePending(true);
    settingsView.setDiveState(diveEnabled);
    renderDiveQueue(queueIndex);
  };
  let diveTogglePending = false;
  void queueReady
    .then(() => player.diveGetState())
    .then(async (state) => {
      void player.startupMark("dive_state_ready", performance.now());
      applyDiveState(state);
      if (diveEnabled && currentTrack) {
        await player
          .diveRestoreAnchor(currentTrack)
          .catch((error) => console.error("failed to restore Dive anchor", error));
        prepareDiveTrack(false, true);
      } else if (diveEnabled) prepareDiveTrack();
      benchDiveDone = true;
      maybeFinishBench();
    })
    .catch(() => {
      benchDiveDone = true;
      maybeFinishBench();
    });
  settingsView.addEventListener("dive-changed", (event) => {
    if (diveTogglePending) return;
    diveTogglePending = true;
    const wasEnabled = diveEnabled;
    const nextEnabled = (event as CustomEvent<{ enabled: boolean }>).detail.enabled;
    invalidateDivePending(!nextEnabled);
    diveCoordinator.clearEmptyResult();
    const request = nextEnabled ? player.diveEnable(currentTrack) : player.diveDisable();
    void request
      .then((state) => {
        applyDiveState(state);
        if (state.state === "error") emitActionFeedback("diveToggle", { error: true });
        else {
          emitActionFeedback("diveToggle", { active: diveEnabled });
          if (diveEnabled && (!currentTrack || lastStatus === "ended")) prepareDiveTrack();
          else if (diveEnabled) prepareDiveTrack(false, true);
        }
      })
      .catch(async () => {
        emitActionFeedback("diveToggle", { error: true });
        try {
          applyDiveState(await player.diveGetState());
        } catch {
          settingsView.setDiveState(wasEnabled);
        }
      })
      .finally(() => {
        diveTogglePending = false;
        settingsView.setDiveState(diveEnabled);
      });
  });

  progress.addEventListener("track-seek", (event) => {
    if (progress.hasAttribute("loading")) return;
    const detail = (event as CustomEvent<{ positionMs: number }>).detail;
    const delta = detail.positionMs - lastPositionMs;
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
      void player
        .seek(detail.positionMs)
        .then(() => notifySeek(delta, detail.positionMs))
        .catch(() =>
          emitActionFeedback(delta < 0 ? "seekBackward" : "seekForward", { error: true }),
        );
    } else {
      notifySeek(delta, detail.positionMs);
    }
  });

  volume.addEventListener("volume-change", (event) => {
    const detail = (event as CustomEvent<{ volume: number }>).detail;
    updateVolume(detail.volume, detail.volume <= 0);
  });

  volume.addEventListener("volume-toggle", (event) => {
    const detail = (event as CustomEvent<{ muted: boolean; volume: number }>).detail;
    updateVolume(detail.muted ? currentVolume : detail.volume, detail.muted);
  });

  sendVolume(currentMuted ? 0 : currentVolume);

  const unlistenDiveRecovered = onDiveRecovered(() => {
    if (waitingForAuthorizedNext && !isPlaying) void advanceAuthorizedNext();
    else diveCoordinator.onRecovered();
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
    if (waitingForAuthorizedNext && !isPlaying) void advanceAuthorizedNext();
    else diveCoordinator.onQueueStateUpdated();
  });

  const updatePlayerControlState = (state: PlayerState): void => {
    dockPlayback?.updateSeek(lastPositionMs, state.duration_ms, state.status === "loading");
    progress.setAttribute("position", String(Math.round(lastPositionMs / 1000)));
    progress.toggleAttribute("loading", state.status === "loading");
    progress.setAttribute("duration", String(Math.round(state.duration_ms / 1000)));
    transport.toggleAttribute("playing", isPlaying);
    refreshDock();
    dive.setPlaying(isPlaying);
  };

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
        queue: { name: null, type: "queue" },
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
      }
    }

    if (playing) {
      if (playTickWallMs === null) {
        playTickWallMs = performance.now();
      }
    } else {
      flushListeningTime();
    }

    updatePlayerControlState(state);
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
      if (remainingMs <= 8000) prefetchNext();
      if (remainingMs <= CROSSFADE_MS + 125) {
        const targetIdx = repeat ? queueIndex : nextIndex(false);
        if (targetIdx >= 0) {
          crossfadeTriggeredForId = currentTrack.id;
          if (repeat) {
            submitCurrentListen(false, currentTrackFailed);
            void playAtIndex(targetIdx, false, CROSSFADE_MS);
          } else {
            void advanceAuthorizedNext(CROSSFADE_MS);
          }
        }
      }
    }

    if (
      !(skipTimer && pendingSkip?.index !== queueIndex) &&
      !(pendingNavigationId && crossfadeTriggeredForId === currentTrack?.id) &&
      state.status === "ended" &&
      lastStatus !== "ended" &&
      queue.length > 0
    ) {
      submitCurrentListen(false, currentTrackFailed);
      if (repeat) {
        void playAtIndex(queueIndex, false, 0, 0, false);
      } else {
        void advanceAuthorizedNext();
      }
    }
    lastStatus = state.status;
  });

  const onBeforeUnload = (): void => {
    disposeContextMenu();
    unwatchVisualVisibility();
    disposeVisuals();
    window.clearTimeout(volumeSaveTimer);
    saveSession();
  };
  window.addEventListener("beforeunload", onBeforeUnload);

  import.meta.hot?.dispose(() => {
    disposeContextMenu();
    unwatchVisualVisibility();
    document.documentElement.removeAttribute("data-visual-hidden");
    disposeVisuals();
    window.clearTimeout(volumeSaveTimer);
    if (genreTimer !== null) window.clearTimeout(genreTimer);
    if (skipTimer) window.clearTimeout(skipTimer);
    window.removeEventListener("beforeunload", onBeforeUnload);
    window.removeEventListener("keydown", onKeyDown, true);
    unlistenDiveRecovered();
    unlistenPlaybackQueue();
    searchView.dispose();
    settingsView.dispose();
    unlistenState();
  });
}
