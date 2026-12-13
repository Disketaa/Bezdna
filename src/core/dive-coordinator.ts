import type { Track } from "./ipc";
import {
  DiveEmptyResult,
  DivePendingRetry,
  PlaybackQueueExecutor,
  canPrepareDive,
  type PlaybackState,
} from "./playback-queue.ts";

type AppendDiveResult = Awaited<ReturnType<PlaybackQueueExecutor["appendDive"]>>;

const MAX_DIVE_CONTEXT_RETRIES = 2;

export interface DiveCoordinatorDeps {
  getActivePlaySeq: () => number;
  getDiveEnabled: () => boolean;
  getPlaybackState: () => PlaybackState;
  getCurrentTrack: () => Track | null;
  getQueueLength: () => number;
  getQueueIndex: () => number;
  getIsPlaying: () => boolean;
  getNextIndex: (wrap: boolean) => number;
  getEntryIdAt: (index: number) => string | null;
  isNavigationBusy: () => boolean;
  getManagedDivePreload: () => string | null;
  setManagedDivePreload: (id: string | null) => void;
  setDiveLoading: (loading: boolean, clear?: boolean) => void;
  awaitSeedAndFeedback: () => Promise<boolean>;
  appendDive: (
    expectedCurrentId: string | null,
    isValid: () => boolean,
  ) => Promise<AppendDiveResult>;
  readQueue: () => Promise<PlaybackState>;
  applyConfirmedState: (state: PlaybackState) => void;
  syncDiveQueue: () => void;
  saveSession: () => void;
  prefetchNext: () => void;
  playNext: () => void;
  handlePreparedEntry: (ctx: {
    request: number;
    expectedPlaySeq: number;
    expectedTrack: Track | null;
    confirmedEntryId: string | null;
    diveEntryId: string;
    track: Track;
    waitStartedAt: number;
    recommendationWaitMs: number;
    isStillValid: () => boolean;
    isAutoplayActive: () => boolean;
  }) => Promise<void>;
  onTiming?: (waitMs: number, result: AppendDiveResult, autoplay: boolean, request: number) => void;
  debug?: (event: string, data: Record<string, unknown>) => void;
}

export interface DiveCoordinator {
  invalidatePending: (clearLoading?: boolean) => void;
  cancelAutoplay: () => void;
  prepare: (autoplay?: boolean, preloadOnly?: boolean, retryEmpty?: boolean) => void;
  onRecovered: () => void;
  onQueueStateUpdated: () => void;
  isPending: () => boolean;
  requestId: () => number;
  clearEmptyResult: () => void;
  hasSuppressedEmptyResult: () => boolean;
}

export function createDiveCoordinator(deps: DiveCoordinatorDeps): DiveCoordinator {
  let diveRequest = 0;
  let diveTrackPending = false;
  let diveTrackAutoplay = false;
  let autoplayAfterEmpty: { entryId: string | null; playSeq: number } | null = null;
  let diveContextRetries = 0;
  let diveContextRetryKey = "";
  const diveEmptyResult = new DiveEmptyResult();
  const divePendingRetry = new DivePendingRetry();

  const cancelAutoplay = (): void => {
    diveTrackAutoplay = false;
    autoplayAfterEmpty = null;
  };

  const invalidatePending = (clearLoading = false): void => {
    cancelAutoplay();
    diveRequest += 1;
    diveTrackPending = false;
    diveContextRetries = 0;
    diveContextRetryKey = "";
    divePendingRetry.take();
    if (clearLoading) deps.setDiveLoading(false);
  };

  const prepare = (autoplay = false, preloadOnly = false, retryEmpty = false): void => {
    if (retryEmpty && !diveTrackPending) diveEmptyResult.clear();
    const expectedPlaySeq = deps.getActivePlaySeq();
    const confirmedEntryId = expectedPlaySeq !== 0 ? deps.getEntryIdAt(deps.getQueueIndex()) : null;
    autoplay ||=
      !deps.getIsPlaying() &&
      autoplayAfterEmpty?.playSeq === expectedPlaySeq &&
      autoplayAfterEmpty.entryId === confirmedEntryId;
    const eligible = (): boolean =>
      deps.getActivePlaySeq() === expectedPlaySeq &&
      !deps.isNavigationBusy() &&
      canPrepareDive(deps.getPlaybackState(), confirmedEntryId);

    const currentTrack = deps.getCurrentTrack();
    const queueLength = deps.getQueueLength();
    const queueIndex = deps.getQueueIndex();
    const isPlaying = deps.getIsPlaying();
    const diveEnabled = deps.getDiveEnabled();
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
      queueLength,
      queueIndex,
      isPlaying,
      nextIndex: deps.getNextIndex(false),
      managedDivePreload: deps.getManagedDivePreload(),
    };
    deps.debug?.("prepareDiveTrack:call", callInfo);

    const blockedReason = !diveEnabled
      ? "dive-disabled"
      : !eligible()
        ? "awaiting-last-occurrence-playing"
        : diveEmptyResult.has(confirmedEntryId, expectedPlaySeq)
          ? "already-returned-no-track"
          : !currentTrack && queueLength === 0 && !autoplay
            ? "empty-queue"
            : !autoplay && !preloadOnly && isPlaying
              ? "already-playing"
              : deps.getNextIndex(false) >= 0
                ? "future-track-exists"
                : null;
    if (blockedReason) {
      deps.debug?.("prepareDiveTrack:skip", { ...callInfo, blockedReason });
      if (!diveTrackPending) deps.setDiveLoading(false);
      return;
    }
    if (diveTrackPending) {
      deps.debug?.("prepareDiveTrack:already-pending", callInfo);
      diveTrackAutoplay ||= autoplay;
      if (retryEmpty) divePendingRetry.request();
      return;
    }
    divePendingRetry.take();
    diveTrackPending = true;
    deps.setDiveLoading(true);
    diveTrackAutoplay = autoplay;
    const request = ++diveRequest;
    const expectedTrack = currentTrack;
    const waitStartedAt = performance.now();
    let retryAfterNull = false;
    let retryAfterContextChange = false;
    deps.debug?.("prepareDiveTrack:start", {
      ...callInfo,
      request,
      expectedTrackId: expectedTrack?.id ?? null,
    });

    void deps
      .awaitSeedAndFeedback()
      .then(async (ready) => {
        deps.debug?.("prepareDiveTrack:seed-ready", {
          request,
          ready,
          diveEnabled: deps.getDiveEnabled(),
          managedDivePreload: deps.getManagedDivePreload(),
          diveTrackAutoplay,
        });
        if (!ready) return;
        const result = await deps.appendDive(
          confirmedEntryId,
          () =>
            request === diveRequest &&
            deps.getDiveEnabled() &&
            eligible() &&
            deps.getCurrentTrack() === expectedTrack,
        );
        const recommendationWaitMs = performance.now() - waitStartedAt;
        if (result.invoked) {
          deps.onTiming?.(recommendationWaitMs, result, diveTrackAutoplay, request);
        }
        if (!result.invoked) {
          const latest = result.before;
          if (
            request === diveRequest &&
            eligible() &&
            deps.getCurrentTrack() === expectedTrack &&
            latest.revision > deps.getPlaybackState().revision &&
            (latest.entries[latest.current_index ?? -1]?.id ?? null) === confirmedEntryId
          ) {
            deps.applyConfirmedState(latest);
            deps.syncDiveQueue();
            if (diveTrackAutoplay && deps.getNextIndex(false) >= 0) deps.playNext();
            else deps.prefetchNext();
          }
          return;
        }
        if (result.failure) {
          const confirmed = result.after;
          if (
            confirmed &&
            confirmed.revision >= deps.getPlaybackState().revision &&
            !deps.isNavigationBusy() &&
            (confirmed.entries[confirmed.current_index ?? -1]?.id ?? null) ===
              deps.getEntryIdAt(deps.getQueueIndex())
          ) {
            deps.applyConfirmedState(confirmed);
            deps.syncDiveQueue();
            deps.saveSession();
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
            if (diveTrackAutoplay)
              autoplayAfterEmpty = { entryId: confirmedEntryId, playSeq: expectedPlaySeq };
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
          !deps.getDiveEnabled() ||
          !eligible() ||
          deps.getCurrentTrack() !== expectedTrack ||
          confirmed.revision < deps.getPlaybackState().revision
        ) {
          const reconcileSeq = deps.getActivePlaySeq();
          void deps
            .readQueue()
            .then((latest) => {
              if (
                deps.getActivePlaySeq() !== reconcileSeq ||
                deps.isNavigationBusy() ||
                latest.revision <= deps.getPlaybackState().revision ||
                (latest.entries[latest.current_index ?? -1]?.id ?? null) !==
                  deps.getEntryIdAt(deps.getQueueIndex())
              )
                return;
              deps.applyConfirmedState(latest);
              deps.syncDiveQueue();
              deps.saveSession();
            })
            .catch((error) => console.error("dive queue reconciliation failed", error));
          return;
        }
        if (!newEntry) {
          if (
            confirmed.entries[confirmed.current_index ?? -1]?.id === confirmedEntryId ||
            (confirmedEntryId === null && confirmed.entries.length === 0)
          ) {
            deps.applyConfirmedState(confirmed);
            deps.syncDiveQueue();
          }
          return;
        }
        autoplayAfterEmpty = null;
        const { id: diveEntryId, track } = newEntry;
        const appendedIndex = confirmed.entries.findIndex((entry) => entry.id === diveEntryId);
        deps.debug?.("prepareDiveTrack:queue-appended", {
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
        if (
          confirmed.revision < deps.getPlaybackState().revision &&
          !deps.getPlaybackState().entries.some((entry) => entry.id === diveEntryId)
        )
          return;
        deps.setManagedDivePreload(diveEntryId);
        deps.applyConfirmedState(confirmed);
        deps.setDiveLoading(false, false);
        deps.syncDiveQueue();
        deps.prefetchNext();

        await deps.handlePreparedEntry({
          request,
          expectedPlaySeq,
          expectedTrack,
          confirmedEntryId,
          diveEntryId,
          track,
          waitStartedAt,
          recommendationWaitMs,
          isStillValid: () =>
            request === diveRequest &&
            deps.getDiveEnabled() &&
            deps.getActivePlaySeq() === expectedPlaySeq &&
            !deps.isNavigationBusy() &&
            deps.getCurrentTrack() === expectedTrack,
          isAutoplayActive: () => diveTrackAutoplay,
        });
      })
      .catch((error) => {
        deps.debug?.("prepareDiveTrack:request-failed", {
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
          deps.getDiveEnabled() &&
          eligible() &&
          ((retryAfterNull && pendingRetry) || retryAfterContextChange);
        deps.debug?.("prepareDiveTrack:finally", {
          request,
          diveRequest,
          stale,
          retryAutoplay,
          wasPreload,
          shouldRetryEmpty: shouldRetry,
          diveEnabled: deps.getDiveEnabled(),
          currentTrackId: deps.getCurrentTrack()?.id ?? null,
        });
        if (stale) return;
        diveTrackPending = false;
        if (shouldRetry) {
          prepare(retryAutoplay, !retryAutoplay, true);
          return;
        }
        deps.setDiveLoading(false);
      });
  };

  return {
    invalidatePending,
    cancelAutoplay,
    prepare,
    onRecovered: () => {
      diveEmptyResult.clear();
      prepare(false, true, true);
    },
    onQueueStateUpdated: () => {
      if (
        deps.getDiveEnabled() &&
        deps.getActivePlaySeq() !== 0 &&
        !deps.isNavigationBusy() &&
        deps.getNextIndex(false) < 0
      ) {
        prepare(false, true);
      }
    },
    isPending: () => diveTrackPending,
    requestId: () => diveRequest,
    clearEmptyResult: () => diveEmptyResult.clear(),
    hasSuppressedEmptyResult: () =>
      diveEmptyResult.has(deps.getEntryIdAt(deps.getQueueIndex()), deps.getActivePlaySeq()),
  };
}
