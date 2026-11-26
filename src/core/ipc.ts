export interface Track {
  id: string;
  title: string;
  artist: string;
  duration_ms: number;
  thumbnail_url?: string;
  avatar_url?: string;
}

export type PlaybackStatus =
  | "idle"
  | "loading"
  | "playing"
  | "paused"
  | "ended"
  | { error: string };

export interface PlayerState {
  status: PlaybackStatus;
  position_ms: number;
  duration_ms: number;
  volume: number;
}

export type AudioPeaks = [number, number, number, number];

export interface IpcEventMap {
  "player:state": PlayerState;
  "player:peaks": AudioPeaks;
}

export async function invoke<T>(
  command: string,
  args?: Record<string, unknown>,
): Promise<T> {
  const api = (
    window as unknown as {
      __TAURI__?: {
        core?: {
          invoke: (c: string, a?: Record<string, unknown>) => Promise<unknown>;
        };
      };
    }
  ).__TAURI__;
  if (!api?.core) {
    throw new Error("Tauri API unavailable");
  }
  return (await api.core.invoke(command, args)) as T;
}

export function listen<K extends keyof IpcEventMap>(
  event: K,
  handler: (payload: IpcEventMap[K]) => void,
): () => void {
  const api = (
    window as unknown as {
      __TAURI__?: {
        event?: {
          listen: (
            e: string,
            h: (msg: { payload: unknown }) => void,
          ) => Promise<() => void>;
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

export const player = {
  search: (query: string, limit: number) =>
    invoke<Track[]>("search", { query, limit }),
  fetchImage: (url: string) => invoke<ArrayBuffer>("fetch_image", { url }),
  playTrack: (trackId: string, durationMs: number) =>
    invoke<void>("play_track", { trackId, durationMs }),
  prefetchTrack: (trackId: string) =>
    invoke<void>("prefetch_track", { trackId }),
  pause: () => invoke<void>("player_pause"),
  resume: () => invoke<void>("player_resume"),
  seek: (positionMs: number) => invoke<void>("player_seek", { positionMs }),
  setVolume: (volume: number) =>
    invoke<void>("player_set_volume", { volume }),
  stop: () => invoke<void>("player_stop"),
  toggleFullscreen: () => invoke<boolean>("toggle_fullscreen"),
};

export function onPlayerState(
  handler: (state: PlayerState) => void,
): () => void {
  return listen("player:state", handler);
}

export function onPlayerPeaks(
  handler: (peaks: AudioPeaks) => void,
): () => void {
  return listen("player:peaks", handler);
}