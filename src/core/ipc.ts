import type { DiveAppendReceipt, PlaybackReplacement, PlaybackState } from "./playback-queue";

export type StreamFailureKind =
  | "unsupported_format"
  | "preview_only"
  | "drm_protected"
  | "private_track"
  | "region_restricted"
  | "third_party_playback_disabled"
  | "network_failure";

export interface Track {
  id: string;
  title: string;
  artist: string;
  artist_credits?: Array<{ name: string; id?: string }>;
  duration_ms: number;
  release_year?: number;
  thumbnail_url?: string;
  avatar_url?: string;
  artist_id?: string;
  permalink_url?: string;
  playable?: boolean;
  unavailable_kind?: StreamFailureKind;
  unavailable_reason?: string;
  genres?: string[];
  tags?: string[];
  genre_source?: string;
  genre_source_level?: "track" | "album" | "artist";
  genre_confidence?: number;
  recording_mbid?: string;
  dive_generated?: boolean;
  dive_entry_id?: string;
}

export interface ResolvedGenre {
  genres: string[];
  tags: string[];
  source: string;
  confidence?: number | null;
  recording_mbid?: string | null;
  dive_apply: {
    stale: boolean;
    seed_updated: boolean;
    pool_updated: number;
    queue_updated: number;
    buffer_replaced: boolean;
  } | null;
}

export type PlaybackStatus =
  "idle" | "loading" | "playing" | "paused" | "ended" | { error: string };

export interface PlayerState {
  status: PlaybackStatus;
  position_ms: number;
  duration_ms: number;
  volume: number;
  play_seq: number;
}

export type AudioPeaks = [number, number, number, number];

export type DiscoveryTier = "close" | "adjacent" | "experimental";
export type PopularityTier = "mainstream" | "moderate" | "underground";

export type RadioMode =
  | { mode: "for_you" }
  | { mode: "genre_radio"; genre: string }
  | { mode: "track_radio"; artist: string; title: string; track_id?: string | null }
  | { mode: "artist_radio"; artist: string }
  | { mode: "deep_discovery"; seed_genre?: string | null };

export type FeedbackType =
  | "like"
  | "unlike"
  | "dislike"
  | "undislike"
  | "manual_replay"
  | "add_to_playlist"
  | "listen_90"
  | "listen_50"
  | "early_skip"
  | "more_like_this"
  | "less_like_this";

interface ScoreBreakdown {
  seed_similarity: number | null;
  long_term_affinity: number | null;
  session_affinity: number | null;
  novelty: number | null;
  genre_relevance: number | null;
  popularity_alignment: number | null;
  repetition_penalty: number;
  negative_feedback_penalty: number;
  final_score: number;
}

interface RecommendationExplanation {
  kind: string;
  summary: string;
  evidence: string[];
  channel: string;
  tier: DiscoveryTier;
  scores: ScoreBreakdown;
}

export interface RadioTrackItem {
  track: Track;
  canonical_key: string;
  recording_mbid?: string | null;
  artist_mbid?: string | null;
  tags: string[];
  discovery_tier: DiscoveryTier;
  popularity_tier?: PopularityTier | null;
  explanation: RecommendationExplanation;
  was_unheard: boolean;
}

export interface RadioQueueSnapshot {
  session_id: number;
  mode: RadioMode;
  discovery_depth: number;
  items: RadioTrackItem[];
  current_index: number | null;
  has_optional_token: boolean;
  status_message?: string | null;
  regenerating: boolean;
}

export interface FeedbackResponse {
  explicit_state: string;
  queue_changed: boolean;
  snapshot: RadioQueueSnapshot;
}

export interface RecommendationSettingsSnapshot {
  has_optional_token: boolean;
  token_hint?: string | null;
  discovery_depth: number;
  cooldown_days: number;
  liked_tracks: number;
  disliked_tracks: number;
  known_artists: number;
  listening_events: number;
}

export interface DiveConfig {
  use_infinite_dive: boolean;
  experimental_russian_rotor: boolean;
  target_pool_size: number;
  buffer_size: number;
  refill_threshold: number;
  min_refill_cooldown_secs: number;
  max_retries: number;
  base_backoff_ms: number;
  request_timeout_ms: number;
  popularity_preset: "niche" | "balanced" | "popular";
  genre_affinity_preset: "broad" | "balanced" | "strict";
  discovery_preset: "familiar" | "balanced" | "exploratory";
  language_affinity_preset: "flexible" | "balanced" | "source_language";
}

export interface AudioSettings {
  normalization_enabled: boolean;
  target_lufs: number;
  normalization_strength: number;
  prevent_clipping: boolean;
  max_gain_db: number;
  ceiling_dbtp: number;
}

export interface YandexAuthStatus {
  status: "idle" | "starting" | "pending" | "connected" | "error";
  message: string;
  verification_url: string | null;
  user_code: string | null;
}

interface IpcEventMap {
  "player:state": PlayerState;
  "player:peaks": AudioPeaks;
  "radio:updated": RadioQueueSnapshot;
  "playback:queue": PlaybackState;
  "dive:recovered": void;
  "updater:progress": UpdateProgress;
}

export type DiveState =
  | { state: "disabled" | "initializing" | "active" | "refilling" | "degraded" | "exhausted" }
  | { state: "error"; detail: string };

async function invoke<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  const api = (
    window as unknown as {
      __TAURI__?: {
        core?: { invoke: (c: string, a?: Record<string, unknown>) => Promise<unknown> };
      };
    }
  ).__TAURI__;
  if (!api?.core) {
    throw new Error("Tauri API unavailable");
  }
  return (await api.core.invoke(command, args)) as T;
}

function listen<K extends keyof IpcEventMap>(
  event: K,
  handler: (payload: IpcEventMap[K]) => void,
): () => void {
  const api = (
    window as unknown as {
      __TAURI__?: {
        event?: {
          listen: (e: string, h: (msg: { payload: unknown }) => void) => Promise<() => void>;
        };
      };
    }
  ).__TAURI__;
  if (!api?.event) {
    return () => {};
  }
  let unlisten: (() => void) | undefined;
  void api.event
    .listen(event, (msg) => handler(msg.payload as IpcEventMap[K]))
    .then((fn) => {
      unlisten = fn;
    });
  return () => unlisten?.();
}

export interface SearchArtist {
  id: string;
  name: string;
  image_url: string | null;
}
interface SearchAlbum {
  id: string;
  title: string;
  artist: string;
  image_url: string | null;
  year: number | null;
}
export type SearchItem =
  | { type: "track"; value: Track }
  | { type: "artist"; value: SearchArtist }
  | { type: "album"; value: SearchAlbum };

export interface SearchUpdate {
  search_id: string;
  source: "yandex" | "soundcloud";
  items: Track[];
  best: SearchItem | null;
  intent: "track" | "artist" | "album" | "mixed";
  artists: SearchArtist[];
  albums: SearchAlbum[];
  done: boolean;
  error: string | null;
}

export async function listenSearch(handler: (payload: SearchUpdate) => void): Promise<() => void> {
  const api = (
    window as unknown as {
      __TAURI__?: {
        event?: {
          listen: (
            event: string,
            callback: (message: { payload: SearchUpdate }) => void,
          ) => Promise<() => void>;
        };
      };
    }
  ).__TAURI__;
  if (!api?.event) throw new Error("Tauri event API unavailable");
  return api.event.listen("search:results", ({ payload }) => handler(payload));
}

export const player = {
  yandexAuthStart: () => invoke<YandexAuthStatus>("yandex_auth_start"),
  yandexAuthStatus: () => invoke<YandexAuthStatus>("yandex_auth_status"),
  yandexAuthOpenBrowser: () => invoke<void>("yandex_auth_open_browser"),
  yandexAuthDisconnect: () => invoke<YandexAuthStatus>("yandex_auth_disconnect"),
  listenBrainzOpenPage: (page: "register" | "settings") =>
    invoke<void>("listenbrainz_open_page", { page }),
  listenBrainzValidateToken: (token: string) =>
    invoke<boolean>("listenbrainz_validate_token", { token }),
  search: (query: string, limit: number) => invoke<Track[]>("search", { query, limit }),
  searchStream: (query: string, searchId: string) =>
    invoke<void>("search_stream", { query, searchId }),
  searchArtistPopular: (id: string) => invoke<Track[]>("search_artist_popular", { id }),
  searchArtistRecent: (id: string) => invoke<Track[]>("search_artist_recent", { id }),
  searchArtistAvatar: (id: string) => invoke<string | null>("search_artist_avatar", { id }),
  fetchImage: (url: string) => invoke<ArrayBuffer>("fetch_image", { url }),
  playTrack: (
    trackId: string,
    durationMs: number,
    crossfadeMs?: number,
    playSeq?: number,
    playbackEntryId?: string,
    automatic?: boolean,
  ) =>
    invoke<void>("play_track", {
      trackId,
      durationMs,
      crossfadeMs,
      playSeq,
      playbackEntryId,
      automatic,
    }),
  prefetchTrack: (trackId: string, entryId: string, currentEntryId: string) =>
    invoke<"ready" | "deferred" | "unsupported" | "superseded">("prefetch_track", {
      trackId,
      entryId,
      currentEntryId,
    }),
  pause: () => invoke<void>("player_pause"),
  resume: () => invoke<void>("player_resume"),
  seek: (positionMs: number) => invoke<void>("player_seek", { positionMs }),
  setVolume: (volume: number) => invoke<void>("player_set_volume", { volume }),
  stop: () => invoke<void>("player_stop"),
  toggleFullscreen: () => invoke<boolean>("toggle_fullscreen"),

  radioStart: (mode: RadioMode, discoveryDepth?: number) =>
    invoke<RadioQueueSnapshot>("radio_start", { mode, discoveryDepth }),
  radioSnapshot: () => invoke<RadioQueueSnapshot>("radio_snapshot"),
  radioSetDepth: (depth: number) => invoke<number>("radio_set_depth", { depth }),
  radioPlayIndex: (index: number) => invoke<RadioTrackItem | null>("radio_play_index", { index }),
  radioReplenish: () => invoke<RadioQueueSnapshot>("radio_replenish"),
  radioSkipUnavailable: (trackId: string) =>
    invoke<RadioQueueSnapshot>("radio_skip_unavailable", { trackId }),
  radioCancel: () => invoke<void>("radio_cancel"),

  diveEnable: (track: Track | null) => invoke<DiveState>("dive_enable", { track }),
  diveRestoreAnchor: (track: Track) => invoke<void>("dive_restore_anchor", { track }),
  diveSetSeed: (
    track: Track | null,
    manual: boolean,
    genre: string | null = null,
    artist: string | null = null,
    artistIds: string[] | null = null,
    artistProvider: string | null = null,
    reason: "manual_search" | "manual_queue_select" | "other" = "other",
  ) =>
    invoke<void>("dive_set_seed", {
      track,
      manual,
      genre,
      artist,
      artistSeed: artistIds && artistProvider ? { ids: artistIds, provider: artistProvider } : null,
      reason,
    }),
  divePlaybackStart: (track: Track, playbackId: string, playbackEntryId: string | null = null) =>
    invoke<void>("dive_playback_start", {
      track,
      playbackId,
      playbackEntryId,
      recommended: Boolean(track.dive_generated),
    }),
  diveDisable: () => invoke<DiveState>("dive_disable"),
  diveGetState: () => invoke<DiveState>("dive_get_state"),
  diveAnchorRevision: () => invoke<number>("dive_anchor_revision"),
  diveSessionAnchorExists: () => invoke<boolean>("dive_session_anchor_exists"),
  diveExportTrace: () => invoke<string>("dive_export_trace"),
  diveAppendToPlaybackQueue: (currentEntryId: string | null, selectNew: boolean) =>
    invoke<DiveAppendReceipt | null>("dive_append_to_playback_queue", {
      currentEntryId,
      selectNew,
    }),
  playbackQueueGet: () => invoke<PlaybackState>("playback_queue_get"),
  playbackQueueReplace: (expected: number, replacement: PlaybackReplacement) =>
    invoke<PlaybackState>("playback_queue_replace", { expected, replacement }),

  submitFeedback: (params: {
    track?: Track;
    playbackId?: string | null;
    trackId?: string;
    artist: string;
    title: string;
    recordingMbid?: string | null;
    artistMbid?: string | null;
    tags?: string[];
    eventType: FeedbackType;
    discoveryTier?: DiscoveryTier;
    popularityTier?: PopularityTier | null;
  }) => invoke<FeedbackResponse>("feedback_submit", params),

  recordListen: (params: {
    track?: Track;
    playbackId?: string | null;
    trackId?: string;
    artist: string;
    title: string;
    recordingMbid?: string | null;
    artistMbid?: string | null;
    tags?: string[];
    actualListenedMs: number;
    durationMs: number;
    wasIntentionalSkip: boolean;
    isTechnicalFailure: boolean;
    radioMode?: string;
    discoveryTier?: DiscoveryTier;
    popularityTier?: PopularityTier | null;
    wasDiscovery: boolean;
  }) => invoke<void>("feedback_record_listen", params),

  getTrackExplicitState: (artist: string, title: string) =>
    invoke<string>("track_explicit_state", { artist, title }),

  enrichTrackGenre: (params: {
    artist: string;
    title: string;
    durationMs?: number;
    genreSource?: string | null;
    genres?: string[];
    tags?: string[];
    recordingMbid?: string | null;
    trackId?: string;
    playbackId?: string | null;
    revision?: number;
  }) => invoke<ResolvedGenre>("enrich_track_genre", params),

  getRecommendationSettings: () =>
    invoke<RecommendationSettingsSnapshot>("recommendation_settings_get"),

  getDiveConfig: () => invoke<DiveConfig>("dive_get_config"),

  setExperimentalRussianRotor: (enabled: boolean) =>
    invoke<DiveConfig>("dive_set_experimental_russian_rotor", { enabled }),

  updateDiveConfig: (config: DiveConfig) => invoke<DiveConfig>("dive_update_config", { config }),

  setDivePopularityPreset: (preset: DiveConfig["popularity_preset"]) =>
    invoke<DiveConfig>("dive_set_popularity_preset", { preset }),

  setDiveGenreAffinityPreset: (preset: DiveConfig["genre_affinity_preset"]) =>
    invoke<DiveConfig>("dive_set_genre_affinity_preset", { preset }),

  setDiveDiscoveryPreset: (preset: DiveConfig["discovery_preset"]) =>
    invoke<DiveConfig>("dive_set_discovery_preset", { preset }),

  setDiveLanguageAffinityPreset: (preset: DiveConfig["language_affinity_preset"]) =>
    invoke<DiveConfig>("dive_set_language_affinity_preset", { preset }),

  clearRecommendationData: () =>
    invoke<RecommendationSettingsSnapshot>("recommendation_data_clear"),

  setListenBrainzToken: (token: string | null) =>
    invoke<RecommendationSettingsSnapshot>("recommendation_set_token", { token }),

  getAudioSettings: () => invoke<AudioSettings>("audio_settings_get"),

  setAudioSettings: (settings: AudioSettings) =>
    invoke<AudioSettings>("audio_settings_set", { settings }),
};

export const windowControls = {
  minimize: () => invoke<void>("window_minimize"),
  toggleMaximize: () => invoke<boolean>("window_toggle_maximize"),
  close: () => invoke<void>("window_close"),
  isMaximized: () => invoke<boolean>("window_is_maximized"),
  setTitle: (title: string) => invoke<void>("window_set_title", { title }),
};

export function onPlayerState(handler: (state: PlayerState) => void): () => void {
  return listen("player:state", handler);
}

export function onPlayerPeaks(handler: (peaks: AudioPeaks) => void): () => void {
  return listen("player:peaks", handler);
}

export function onRadioUpdated(handler: (snapshot: RadioQueueSnapshot) => void): () => void {
  return listen("radio:updated", handler);
}

export function onPlaybackQueueUpdated(handler: (state: PlaybackState) => void): () => void {
  return listen("playback:queue", handler);
}

export function onDiveRecovered(handler: () => void): () => void {
  return listen("dive:recovered", handler);
}

export interface UpdateInfo {
  version: string;
  downloadUrl: string;
  sizeBytes: number;
  sizeMb: number;
  date: string;
}

export interface UpdateProgress {
  stage: "downloading" | "installing";
  downloadedBytes: number;
  totalBytes: number;
  percent: number;
}

export const updater = {
  check: () => invoke<UpdateInfo | null>("updater_check"),
  install: (downloadUrl: string) => invoke<void>("updater_install", { downloadUrl }),
  cancel: () => invoke<void>("updater_cancel"),
};

export function onUpdateProgress(handler: (progress: UpdateProgress) => void): () => void {
  return listen("updater:progress", handler);
}
