import "@fontsource/inter/latin-400.css";
import "@fontsource/inter/latin-500.css";
import "@fontsource/inter/latin-600.css";
import "@fontsource/inter/latin-700.css";
import "@fontsource/inter/cyrillic-400.css";
import "@fontsource/inter/cyrillic-500.css";
import "@fontsource/inter/cyrillic-600.css";
import "@fontsource/inter/cyrillic-700.css";
import "./styles/base.css";
import "./views/layout.css";
import "./components/album-cover";
import type { AlbumCover } from "./components/album-cover";
import "./components/album-metadata";
import type { AlbumMetadata } from "./components/album-metadata";
import "./components/discovery";
import "./components/playback-dock";
import "./components/transport-controls";
import "./components/track-progress";
import "./components/volume-control";
import "./components/now-playing";
import "./components/genre-button";
import "./components/gradient-canvas";
import type { GradientCanvas } from "./components/gradient-canvas";
import "./views/search-view";
import type { SearchView } from "./views/search-view";
import waveformUrl from "./assets/waveform.svg?url";
import { applyAccentColor, getAverageColor } from "./core/averagecolor";
import { onPlayerPeaks, onPlayerState, player, type PlaybackStatus, type Track } from "./core/ipc";

const SESSION_KEY = "music-streamer:session";

interface SavedSession {
  track: Track | null;
  queue: Track[];
  queueIndex: number;
  shuffle: boolean;
  repeat: boolean;
  activeTab: "search" | "discovery";
  volume: number;
  muted: boolean;
}

function loadSavedSession(): SavedSession | null {
  try {
    const raw = sessionStorage.getItem(SESSION_KEY);
    if (!raw) return null;
    const parsed = JSON.parse(raw) as Partial<SavedSession>;
    if (!parsed || typeof parsed !== "object") return null;
    return {
      track: parsed.track && typeof parsed.track.id === "string" ? parsed.track : null,
      queue: Array.isArray(parsed.queue) ? parsed.queue : [],
      queueIndex: typeof parsed.queueIndex === "number" ? parsed.queueIndex : -1,
      shuffle: Boolean(parsed.shuffle),
      repeat: Boolean(parsed.repeat),
      activeTab: parsed.activeTab === "discovery" ? "discovery" : "search",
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

const app = document.querySelector<HTMLDivElement>("#app");
if (app) {
  const saved = loadSavedSession();
  const gradientCanvas = document.createElement("gradient-canvas") as GradientCanvas;
  const layout = document.createElement("div");
  layout.className = "layout";

  const main = document.createElement("div");
  main.className = "main";
  const searchView = document.createElement("search-view") as SearchView;

  const cover = document.createElement("album-cover") as AlbumCover;
  cover.setAttribute("alt", "");
  const meta = document.createElement("album-metadata") as AlbumMetadata;
  meta.setAttribute("title", "Track name");
  meta.setAttribute("author", "Kael");
  meta.setAttribute("year", "2026");
  meta.setAttribute("tracks", "12");
  const discovery = document.createElement("discovery-block");
  const row = document.createElement("div");
  row.className = "discovery__row";
  const genre = document.createElement("genre-button");
  genre.setAttribute("genre", "Breakcore");
  genre.setAttribute("icon", waveformUrl);
  row.append(cover, genre);
  discovery.append(row, meta);
  main.append(searchView, discovery);

  let activeTab: "search" | "discovery" = saved?.activeTab ?? "search";
  let currentTrack: Track | null = saved?.track ?? null;
  let queue: Track[] = saved?.queue ?? [];
  let queueIndex = saved?.queueIndex ?? -1;
  let history: number[] = [];
  let shuffle = saved?.shuffle ?? false;
  let repeat = saved?.repeat ?? false;
  let currentVolume = saved?.volume ?? 0.7;
  let currentMuted = saved?.muted ?? false;
  let lastPositionMs = 0;
  let lastStatus: PlaybackStatus = "idle";
  let prefetchedForIndex = -1;

  const saveSession = (): void => {
    try {
      const payload: SavedSession = {
        track: currentTrack,
        queue,
        queueIndex,
        shuffle,
        repeat,
        activeTab,
        volume: currentVolume,
        muted: currentMuted,
      };
      sessionStorage.setItem(SESSION_KEY, JSON.stringify(payload));
    } catch {
      // Ignore storage quota/availability failures
    }
  };

  const sidebar = document.createElement("nav");
  sidebar.className = "sidebar";
  const tabs: Array<{ id: "search" | "discovery"; label: string }> = [
    { id: "search", label: "Search" },
    { id: "discovery", label: "Discovery" },
  ];
  const tabButtons = new Map<string, HTMLButtonElement>();
  const setTab = (nextId: "search" | "discovery"): void => {
    activeTab = nextId;
    searchView.hidden = nextId !== "search";
    discovery.hidden = nextId !== "discovery";
    for (const [id, btn] of tabButtons) {
      btn.classList.toggle("sidebar__item--active", id === nextId);
    }
    saveSession();
  };
  for (const tab of tabs) {
    const button = document.createElement("button");
    button.className = "sidebar__item";
    button.type = "button";
    button.textContent = tab.label;
    button.addEventListener("click", () => setTab(tab.id));
    tabButtons.set(tab.id, button);
    sidebar.appendChild(button);
  }
  setTab(activeTab);

  const dock = document.createElement("playback-dock");
  const nowPlaying = document.createElement("now-playing");
  const transport = document.createElement("transport-controls");
  const progress = document.createElement("track-progress");
  const volume = document.createElement("volume-control");
  volume.setAttribute("volume", String(currentVolume));
  volume.toggleAttribute("muted", currentMuted);
  dock.append(nowPlaying, transport, progress, volume);

  layout.append(sidebar, main);
  app.replaceChildren(gradientCanvas, layout, dock);
  transport.querySelector(".transport-shuffle")?.toggleAttribute("toggled", shuffle);
  transport.querySelector(".transport-repeat")?.toggleAttribute("toggled", repeat);

  let coverRequestId = 0;
  let coverObjectUrl: string | null = null;
  let avatarObjectUrl: string | null = null;

  const resetTheme = (): void => {
    applyAccentColor(null);
    gradientCanvas.setPalette(null);
  };

  const fetchImageObjectUrl = async (primaryUrl: string, fallbackUrl?: string): Promise<string> => {
    const bytes = await player.fetchImage(primaryUrl).catch((err) => {
      if (fallbackUrl && fallbackUrl !== primaryUrl) {
        return player.fetchImage(fallbackUrl);
      }
      throw err;
    });
    const type = sniffImageMime(new Uint8Array(bytes));
    return URL.createObjectURL(type ? new Blob([bytes], { type }) : new Blob([bytes]));
  };

  const setNowPlaying = (track: Track): void => {
    nowPlaying.setAttribute("title", track.title);
    nowPlaying.setAttribute("artist", track.artist);
    meta.setAttribute("title", track.title);
    meta.setAttribute("author", track.artist);
    meta.removeAttribute("year");
    meta.removeAttribute("tracks");
    const requestId = ++coverRequestId;
    if (coverObjectUrl) {
      URL.revokeObjectURL(coverObjectUrl);
      coverObjectUrl = null;
    }
    if (avatarObjectUrl) {
      URL.revokeObjectURL(avatarObjectUrl);
      avatarObjectUrl = null;
    }
    nowPlaying.removeAttribute("cover");
    nowPlaying.removeAttribute("avatar");
    meta.removeAttribute("avatar");
    cover.removeAttribute("src");
    cover.setAttribute("alt", track.title);

    const avatarUrl = track.avatar_url ?? "";
    if (avatarUrl) {
      const smallAvatarUrl = avatarUrl.includes("-large.")
        ? avatarUrl.replace("-large.", "-t50x50.")
        : avatarUrl;
      void fetchImageObjectUrl(smallAvatarUrl, avatarUrl)
        .then((objectUrl) => {
          if (requestId !== coverRequestId) {
            URL.revokeObjectURL(objectUrl);
            return;
          }
          avatarObjectUrl = objectUrl;
          nowPlaying.setAttribute("avatar", objectUrl);
          meta.setAttribute("avatar", objectUrl);
        })
        .catch(() => {});
    }

    const coverUrl = track.thumbnail_url ?? "";
    if (!coverUrl) {
      resetTheme();
      return;
    }

    const hiResUrl = coverUrl.includes("-large.")
      ? coverUrl.replace("-large.", "-t500x500.")
      : coverUrl;

    void fetchImageObjectUrl(hiResUrl, coverUrl)
      .then(async (objectUrl) => {
        if (requestId !== coverRequestId) {
          URL.revokeObjectURL(objectUrl);
          return;
        }
        coverObjectUrl = objectUrl;
        nowPlaying.setAttribute("cover", objectUrl);
        cover.setAttribute("src", objectUrl);

        try {
          const palette = await getAverageColor(objectUrl);
          if (requestId !== coverRequestId) return;
          applyAccentColor(palette);
          gradientCanvas.setPalette(palette);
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
          resetTheme();
        }
      });
  };

  const sniffImageMime = (head: Uint8Array): string => {
    if (head[0] === 0xff && head[1] === 0xd8) return "image/jpeg";
    if (head[0] === 0x89 && head[1] === 0x50 && head[2] === 0x4e && head[3] === 0x47) {
      return "image/png";
    }
    if (head[0] === 0x52 && head[1] === 0x49 && head[2] === 0x46 && head[3] === 0x46) {
      return "image/webp";
    }
    if (head[0] === 0x47 && head[1] === 0x49 && head[2] === 0x46) return "image/gif";
    return "";
  };

  const prefetchNext = (): void => {
    if (queue.length <= 1 || queueIndex < 0) return;
    if (prefetchedForIndex === queueIndex) return;
    const candidate = !shuffle && queueIndex + 1 < queue.length
      ? queue[queueIndex + 1]
      : repeat && queueIndex + 1 >= queue.length
        ? queue[0]
        : undefined;
    if (!candidate) return;
    prefetchedForIndex = queueIndex;
    void player.prefetchTrack(candidate.id).catch(() => {});
  };

  const playTrackItem = (track: Track): void => {
    currentTrack = track;
    setNowPlaying(track);
    saveSession();
    searchView.setActiveTrackId(track.id);
    prefetchedForIndex = -1;
    lastPositionMs = 0;
    progress.setAttribute("position", "0");
    progress.setAttribute("duration", String(Math.round(track.duration_ms / 1000)));
    progress.toggleAttribute("loading", true);
    transport.toggleAttribute("error", false);
    transport.removeAttribute("error-message");
    void player.playTrack(track.id, track.duration_ms).catch((error) => {
      console.error("playback failed", error);
      progress.toggleAttribute("loading", false);
      transport.toggleAttribute("error", true);
      transport.setAttribute("error-message", String(error));
    });
  };

  const playAtIndex = (index: number, recordHistory = true): void => {
    const track = queue[index];
    if (!track) return;
    if (recordHistory && queueIndex >= 0 && queueIndex !== index) {
      history.push(queueIndex);
      if (history.length > 100) history.shift();
    }
    queueIndex = index;
    playTrackItem(track);
  };

  const nextIndex = (wrap: boolean): number => {
    if (queue.length === 0) return -1;
    if (shuffle && queue.length > 1) {
      let pick = Math.floor(Math.random() * queue.length);
      if (pick === queueIndex) {
        pick = (pick + 1) % queue.length;
      }
      return pick;
    }
    if (queueIndex + 1 < queue.length) return queueIndex + 1;
    return wrap ? 0 : -1;
  };

  const playNext = (wrap: boolean): void => {
    const idx = nextIndex(wrap);
    if (idx >= 0) playAtIndex(idx);
  };

  const playPrev = (): void => {
    if (queue.length === 0) return;
    if (lastPositionMs > 3000) {
      lastPositionMs = 0;
      progress.setAttribute("position", "0");
      void player.seek(0);
      return;
    }
    const prevFromHistory = history.pop();
    if (prevFromHistory !== undefined && prevFromHistory >= 0 && prevFromHistory < queue.length) {
      playAtIndex(prevFromHistory, false);
      return;
    }
    if (queueIndex > 0) {
      playAtIndex(queueIndex - 1, false);
    } else if (repeat) {
      playAtIndex(queue.length - 1, false);
    } else {
      lastPositionMs = 0;
      progress.setAttribute("position", "0");
      void player.seek(0);
    }
  };

  searchView.addEventListener("track-select", (event) => {
    const detail = (event as CustomEvent<{ track: Track }>).detail;
    const list = searchView.getTracks();
    const idx = list.findIndex((item) => item.id === detail.track.id);
    if (idx >= 0) {
      queue = [...list];
      queueIndex = idx;
      history = [];
    } else {
      queue = [detail.track];
      queueIndex = 0;
      history = [];
    }
    playTrackItem(detail.track);
  });

  transport.addEventListener("transport-toggle", (event) => {
    const detail = (event as CustomEvent<{ playing: boolean }>).detail;
    if (detail.playing) {
      void player.resume();
    } else {
      void player.pause();
    }
  });

  transport.addEventListener("transport-prev", () => {
    playPrev();
  });

  transport.addEventListener("transport-next", () => {
    playNext(true);
  });

  if (currentTrack) {
    setNowPlaying(currentTrack);
    progress.setAttribute("duration", String(Math.round(currentTrack.duration_ms / 1000)));
    searchView.setActiveTrackId(currentTrack.id);
  }

  transport.addEventListener("transport-shuffle", (event) => {
    shuffle = (event as CustomEvent<{ active: boolean }>).detail.active;
    saveSession();
  });

  transport.addEventListener("transport-repeat", (event) => {
    repeat = (event as CustomEvent<{ active: boolean }>).detail.active;
    saveSession();
  });

  progress.addEventListener("track-seek", (event) => {
    const detail = (event as CustomEvent<{ positionMs: number }>).detail;
    lastPositionMs = detail.positionMs;
    void player.seek(detail.positionMs);
  });

  volume.addEventListener("volume-change", (event) => {
    const detail = (event as CustomEvent<{ volume: number }>).detail;
    currentVolume = detail.volume;
    currentMuted = detail.volume <= 0;
    saveSession();
    void player.setVolume(detail.volume);
  });

  volume.addEventListener("volume-toggle", (event) => {
    const detail = (event as CustomEvent<{ muted: boolean; volume: number }>).detail;
    currentMuted = detail.muted;
    if (!detail.muted && detail.volume > 0) {
      currentVolume = detail.volume;
    }
    saveSession();
    void player.setVolume(detail.muted ? 0 : currentVolume);
  });

  void player.setVolume(currentMuted ? 0 : currentVolume).catch(() => {});

  const unlistenPeaks = onPlayerPeaks((peaks) => {
    cover.setPeaks(peaks);
    meta.setPeaks(peaks);
    gradientCanvas.setPeaks(peaks);
  });

  const unlistenState = onPlayerState((state) => {
    lastPositionMs = state.position_ms;
    progress.toggleAttribute("loading", state.status === "loading");
    progress.setAttribute("position", String(Math.round(state.position_ms / 1000)));
    progress.setAttribute("duration", String(Math.round(state.duration_ms / 1000)));
    const playing = state.status === "playing";
    document.body.dataset.playing = playing ? "true" : "false";
    transport.toggleAttribute("playing", playing);
    cover.setAttribute("playing", playing ? "true" : "false");
    meta.setPlaying(playing);
    gradientCanvas.setPlaying(playing);
    if (playing && lastStatus !== "playing") {
      prefetchNext();
    }

    if (state.status === "ended" && lastStatus !== "ended" && queue.length > 0) {
      if (repeat && queue.length === 1) {
        playAtIndex(0, false);
      } else {
        playNext(repeat);
      }
    }
    lastStatus = state.status;
  });

  const onKeyDown = (event: KeyboardEvent): void => {
    if (event.key === "F11" && !event.repeat) {
      event.preventDefault();
      void player.toggleFullscreen().catch(() => {
        if (document.fullscreenElement) {
          void document.exitFullscreen().catch(() => {});
        } else {
          void document.documentElement.requestFullscreen().catch(() => {});
        }
      });
    }
  };
  window.addEventListener("keydown", onKeyDown);

  import.meta.hot?.dispose(() => {
    window.removeEventListener("keydown", onKeyDown);
    unlistenPeaks();
    unlistenState();
    if (coverObjectUrl) {
      URL.revokeObjectURL(coverObjectUrl);
      coverObjectUrl = null;
    }
    if (avatarObjectUrl) {
      URL.revokeObjectURL(avatarObjectUrl);
      avatarObjectUrl = null;
    }
  });
}