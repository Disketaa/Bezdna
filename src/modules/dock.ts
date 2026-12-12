import {
  playbackShortcuts,
  previousTrackShortcuts,
  nextTrackShortcuts,
  shuffleShortcuts,
  repeatShortcuts,
  muteShortcuts,
  likeShortcuts,
  dislikeShortcuts,
  volumeUpShortcuts,
  volumeDownShortcuts,
} from "../core/shortcuts";
import { t } from "../core/i18n";
import { formatPlaybackTime } from "../core/time";
import type { BezdnaButton } from "../ui/primitives/button";
import type { BezdnaSeekBar, SliderBehavior } from "../ui/primitives/seek-bar";
import type { BezdnaIcon } from "../ui/primitives/icon";
import type { BezdnaSkeleton } from "../ui/primitives/skeleton";
import type { BezdnaText } from "../ui/primitives/text";
import { onPlayerPeaks, type Track } from "../core/ipc";
import type { BezdnaQueueStrip, QueueStripItem } from "../ui/components/queue-strip";
import type { PlaybackEntry } from "../core/playback-queue";
import { ImageResources, type ImageLease } from "./image-resources";
import { attachArtworkGlow } from "./artwork-glow";
import { mountArtworkBackground } from "./artwork-background";
import { updateArtworkPeaks } from "./artwork-peaks";

function largeCoverUrl(source: string): string {
  try {
    const url = new URL(source);
    if (
      (url.hostname === "music-avatars.music.yandex.net" ||
        url.hostname === "avatars.yandex.net") &&
      url.pathname.endsWith("/200x200")
    ) {
      url.pathname = url.pathname.replace(/\/200x200$/, "/1000x1000");
      return url.toString();
    }
  } catch {
    return source;
  }
  return source.includes("-large.") ? source.replace("-large.", "-t500x500.") : source;
}

export const volumeSliderBehavior: SliderBehavior = {
  wheelStep: 5,
  continuous: true,
  followPosition: true,
  preview: (target, position, hoverTarget) => ({
    text: `${target}%`,
    shortcuts: (hoverTarget < position ? volumeDownShortcuts : volumeUpShortcuts).join(" "),
  }),
};

export function mountDockPlayback(
  constructors: {
    button: typeof BezdnaButton;
    icon: typeof BezdnaIcon;
    seekBar: typeof BezdnaSeekBar;
    text: typeof BezdnaText;
    skeleton: typeof BezdnaSkeleton;
    queueStrip: typeof BezdnaQueueStrip;
  },
  dock: HTMLElement,
  main: HTMLElement,
  toggle: () => void,
  skip: (direction: -1 | 1) => void,
  shuffle: () => void,
  repeat: () => void,
  seek: (positionMs: number) => void,
  selectQueueEntry: (id: string) => void,
  setVolume: (volume: number) => void,
  toggleMute: () => void,
  fetchImage: (url: string) => Promise<ArrayBuffer>,
  resolveArtistAvatar: (artistId: string) => Promise<string | null>,
  toggleLike: (dislike: boolean) => void,
): {
  update: (playing: boolean, available: boolean, repeating: boolean, track: Track | null) => void;
  animatePress: () => void;
  animateSkip: (direction: -1 | 1) => void;
  animateMode: (mode: "shuffle" | "repeat") => void;
  animateMute: () => void;
  updateSeek: (positionMs: number, durationMs: number, loading: boolean) => void;
  updateQueue: (entries: PlaybackEntry[], currentIndex: number) => void;
  updateVolume: (volume: number, muted: boolean) => void;
  updateLike: (liked: boolean, disliked: boolean) => void;
  dispose: () => void;
} {
  const images = new ImageResources(fetchImage);
  let disposed = false;
  const button = new constructors.button();
  button.variant = "playback";
  button.shortcut = playbackShortcuts.join(" ");
  const icon = new constructors.icon();
  icon.size = 32;
  button.content = [icon];
  button.addEventListener("pointerdown", (event) => {
    if (event.pointerType === "mouse") event.preventDefault();
  });
  button.addEventListener("click", toggle);
  const createControl = (
    name: string,
    label: string,
    shortcut: readonly string[],
    action: () => void,
  ): { frame: HTMLElement; button: BezdnaButton } => {
    const frame = dock.ownerDocument.createElement("div");
    frame.className = "dock-control";
    const control = new constructors.button();
    control.variant = "navigation";
    control.size = "compact";
    control.shortcut = shortcut.join(" ");
    control.label = label;
    const glyph = new constructors.icon();
    glyph.name = name;
    glyph.size = 32;
    control.content = [glyph];
    control.addEventListener("pointerdown", (event) => {
      if (event.pointerType === "mouse") event.preventDefault();
    });
    control.addEventListener("click", action);
    frame.append(control);
    return { frame, button: control };
  };
  const previous = createControl("previous", t("previousTrack"), previousTrackShortcuts, () =>
    skip(-1),
  );
  const next = createControl("next", t("nextTrack"), nextTrackShortcuts, () => skip(1));
  const shuffleControl = createControl("shuffle", t("shuffleQueue"), shuffleShortcuts, shuffle);
  const repeatControl = createControl("loop", t("repeat"), repeatShortcuts, repeat);
  const seekFrame = dock.ownerDocument.createElement("div");
  seekFrame.className = "dock-seek";
  const seekBar = new constructors.seekBar();
  seekBar.showDisabledTrack = true;
  seekBar.label = t("seekPosition");
  seekBar.duration = 0;
  seekBar.addEventListener("seek", (event) => seek((event as CustomEvent<number>).detail));
  seekFrame.append(seekBar);
  const queueFrame = dock.ownerDocument.createElement("div");
  queueFrame.className = "dock-queue";
  const elapsedFrame = dock.ownerDocument.createElement("div");
  elapsedFrame.className = "dock-queue-time";
  const elapsed = new constructors.text();
  elapsed.value = "0:00";
  elapsedFrame.append(elapsed);
  const queueContent = dock.ownerDocument.createElement("div");
  queueContent.className = "dock-queue-content";
  const queueStrip = new constructors.queueStrip();
  queueStrip.playLabel = t("playCard");
  queueStrip.addEventListener("queue-select", (event) =>
    selectQueueEntry((event as CustomEvent<string>).detail),
  );
  queueContent.append(queueStrip);
  const durationFrame = dock.ownerDocument.createElement("div");
  durationFrame.className = "dock-queue-time";
  const duration = new constructors.text();
  duration.value = "0:00";
  durationFrame.append(duration);
  queueFrame.append(elapsedFrame, queueContent, durationFrame);
  let queueKey = "";
  const queueImages = new Map<string, { source: string; lease: ImageLease; url?: string }>();
  let queueItems: QueueStripItem[] = [];
  const updateQueue = (entries: PlaybackEntry[], currentIndex: number): void => {
    const end = Math.min(entries.length, Math.max(currentIndex + 1, 6));
    const visible = entries.slice(Math.max(0, end - 6), end);
    const key = JSON.stringify([
      currentIndex,
      visible.map((entry) => [
        entry.id,
        entry.track.title,
        entry.track.artist,
        entry.track.thumbnail_url,
        entry.track.playable,
      ]),
    ]);
    if (key === queueKey) return;
    queueKey = key;
    const sources = new Map(visible.map((entry) => [entry.id, entry.track.thumbnail_url ?? ""]));
    for (const [id, image] of queueImages) {
      if (sources.get(id) !== image.source) {
        image.lease.release();
        queueImages.delete(id);
      }
    }
    queueItems = visible.map((entry) => ({
      id: entry.id,
      title: entry.track.title,
      artist: entry.track.artist,
      active: entry.id === entries[currentIndex]?.id,
      disabled: entry.track.playable === false,
      image: queueImages.get(entry.id)?.url,
    }));
    queueStrip.items = queueItems;
    for (const entry of visible) {
      const source = entry.track.thumbnail_url;
      if (!source || queueImages.has(entry.id)) continue;
      const image = { source, lease: images.acquire(source), url: undefined as string | undefined };
      queueImages.set(entry.id, image);
      void image.lease.url.then((url) => {
        if (!url || disposed || queueImages.get(entry.id) !== image) return;
        image.url = url;
        const item = queueItems.find((candidate) => candidate.id === entry.id);
        if (item) {
          item.image = url;
          queueStrip.items = queueItems;
        }
      });
    }
  };
  const coverFrame = dock.ownerDocument.createElement("div");
  coverFrame.className = "dock-cover";
  const artworkFrame = dock.ownerDocument.createElement("div");
  artworkFrame.className = "artwork-frame dock-artwork-frame";
  artworkFrame.hidden = true;
  const skeleton = new constructors.skeleton();
  skeleton.hidden = true;
  const cover = dock.ownerDocument.createElement("img");
  cover.className = "dock-artwork";
  cover.alt = "";
  cover.hidden = true;
  const likeFrame = dock.ownerDocument.createElement("div");
  likeFrame.className = "dock-like";
  const likeButton = new constructors.button();
  likeButton.variant = "navigation";
  likeButton.rounded = true;
  const likeIcon = new constructors.icon();
  likeIcon.size = 16;
  likeIcon.animateChanges = true;
  likeButton.content = [likeIcon];
  let altHeld = false;
  let liked = false;
  let disliked = false;
  likeButton.addEventListener("click", (event) =>
    toggleLike(altHeld || (event instanceof MouseEvent && event.altKey)),
  );
  likeFrame.append(likeButton);
  const details = dock.ownerDocument.createElement("div");
  details.className = "dock-track-details text-appear";
  const titleFrame = dock.ownerDocument.createElement("div");
  titleFrame.className = "dock-track-title";
  const artistFrame = dock.ownerDocument.createElement("div");
  artistFrame.className = "dock-track-artist";
  const title = new constructors.text();
  title.variant = "track-title";
  const artist = new constructors.text();
  const artistLabel = dock.ownerDocument.createElement("div");
  artistLabel.className = "dock-artist-label";
  artistLabel.append(artist);
  const avatar = dock.ownerDocument.createElement("img");
  avatar.className = "dock-artist-avatar";
  avatar.alt = "";
  avatar.hidden = true;
  const avatarFrame = dock.ownerDocument.createElement("span");
  avatarFrame.className = "dock-artist-avatar-frame";
  avatarFrame.append(avatar);
  titleFrame.append(title);
  artistFrame.append(artistLabel, avatarFrame);
  details.append(titleFrame, artistFrame);
  artworkFrame.append(skeleton, cover, likeFrame);
  coverFrame.append(artworkFrame, details);
  const artworkStage = dock.ownerDocument.createElement("div");
  artworkStage.className = "main-artwork-stage";
  artworkStage.hidden = true;
  const glow = dock.ownerDocument.createElement("canvas");
  glow.className = "main-artwork-glow";
  glow.setAttribute("aria-hidden", "true");
  const mainArtworkFrame = dock.ownerDocument.createElement("div");
  mainArtworkFrame.className = "artwork-frame main-artwork-frame";
  const mainCover = dock.ownerDocument.createElement("img");
  mainCover.className = "main-artwork";
  mainCover.alt = "";
  mainCover.hidden = true;
  const bassLight = dock.ownerDocument.createElement("canvas");
  bassLight.className = "artwork-peak-bass";
  const highLight = dock.ownerDocument.createElement("canvas");
  highLight.className = "artwork-peak-high";
  const darkBlurMask = dock.ownerDocument.createElement("div");
  darkBlurMask.className = "main-artwork-dark-mask";
  darkBlurMask.setAttribute("aria-hidden", "true");
  const darkBlur = dock.ownerDocument.createElement("img");
  darkBlur.className = "main-artwork-dark-blur";
  darkBlur.alt = "";
  darkBlurMask.append(darkBlur);
  const mainDetails = dock.ownerDocument.createElement("div");
  mainDetails.className = "main-track-details text-appear";
  const mainTitleFrame = dock.ownerDocument.createElement("div");
  mainTitleFrame.className = "main-track-title";
  const mainTitle = new constructors.text();
  mainTitle.variant = "display-track";
  const mainArtistFrame = dock.ownerDocument.createElement("div");
  mainArtistFrame.className = "main-track-artist";
  const mainArtist = new constructors.text();
  mainArtist.variant = "display-artist";
  mainTitleFrame.append(mainTitle);
  mainArtistFrame.append(mainArtist);
  mainDetails.append(mainTitleFrame, mainArtistFrame);
  mainArtworkFrame.append(mainCover, darkBlurMask, bassLight, highLight);
  artworkStage.append(glow, mainArtworkFrame, mainDetails);
  main.append(artworkStage);
  const artworkBackground = mountArtworkBackground(main);
  attachArtworkGlow(mainCover, glow, (data, size) => {
    artworkBackground.setArtwork(data, size);
    darkBlur.src = mainCover.src;
    updateArtworkPeaks(mainCover, [bassLight, highLight], darkBlurMask);
  });
  const document = dock.ownerDocument;
  const reducedMotion = document.defaultView!.matchMedia("(prefers-reduced-motion: reduce)");
  let artworkPlaying = false;
  let artworkPeak = 0;
  let bassAverage = 0;
  let highAverage = 0;
  let bassLevelPrevious = 0;
  let highLevelPrevious = 0;
  let peakTime = 0;
  let peakTimeout: number | undefined;
  let accentTimeout: number | undefined;
  let lastAccent = -Infinity;
  const setArtworkPeak = (peak: number): void => {
    if (peak === artworkPeak) return;
    artworkPeak = peak;
    main.style.setProperty("--artwork-peak", String(peak / 32));
  };
  const resetArtworkPeak = (): void => {
    setArtworkPeak(0);
    bassAverage = 0;
    highAverage = 0;
    bassLevelPrevious = 0;
    highLevelPrevious = 0;
    mainArtworkFrame.removeAttribute("data-bass-attack");
    mainArtworkFrame.removeAttribute("data-high-attack");
    peakTime = 0;
    if (peakTimeout !== undefined) document.defaultView!.clearTimeout(peakTimeout);
    peakTimeout = undefined;
    if (accentTimeout !== undefined) document.defaultView!.clearTimeout(accentTimeout);
    accentTimeout = undefined;
    lastAccent = -Infinity;
    main.removeAttribute("data-artwork-accent");
    main.style.removeProperty("--artwork-bass");
    main.style.removeProperty("--artwork-high");
    bassLight.style.removeProperty("opacity");
    highLight.style.removeProperty("opacity");
    glow.style.removeProperty("opacity");
    artworkBackground.setIntensity(0);
  };
  const unlistenArtworkPeaks = onPlayerPeaks(([bass, lowMid, highMid, treble]) => {
    if (!artworkPlaying || document.hidden || reducedMotion.matches) return;
    if (mainCover.hidden) return;
    const energy = Math.max(bass, lowMid * 0.8, highMid * 0.6, treble * 0.4) / 255;
    setArtworkPeak(Math.round(Math.sqrt(energy) * 32));
    const now = performance.now();
    const elapsed = peakTime ? Math.min((now - peakTime) / 1000, 1) : 0;
    peakTime = now;
    const bassInput = bass / 255;
    const highInput = Math.max(treble, highMid * 0.6) / 255;
    const smoothing = 1 - Math.exp(-elapsed / 0.65);
    bassAverage += (bassInput - bassAverage) * smoothing;
    highAverage += (highInput - highAverage) * smoothing;
    const bassLevel = Math.round(Math.min(1, Math.max(0, bassInput - bassAverage) * 3) * 32) / 32;
    const highLevel = Math.round(Math.min(1, Math.max(0, highInput - highAverage) * 3) * 32) / 32;
    if (bassInput > 0.45 && bassLevel > 0.55 && now - lastAccent >= 2400) {
      lastAccent = now;
      main.setAttribute("data-artwork-accent", "");
      accentTimeout = document.defaultView!.setTimeout(() => {
        main.removeAttribute("data-artwork-accent");
        accentTimeout = undefined;
      }, 140);
    }
    mainArtworkFrame.toggleAttribute("data-bass-attack", bassLevel > bassLevelPrevious);
    mainArtworkFrame.toggleAttribute("data-high-attack", highLevel > highLevelPrevious);
    bassLevelPrevious = bassLevel;
    highLevelPrevious = highLevel;
    main.style.setProperty("--artwork-bass", String(bassLevel));
    main.style.setProperty("--artwork-high", String(highLevel));
    bassLight.style.opacity = String(0.24 * bassLevel);
    highLight.style.opacity = String(0.24 * highLevel);
    glow.style.opacity = String(0.24 + 0.76 * Math.max(bassLevel, highLevel));
    artworkBackground.setIntensity(Math.sqrt(energy));
    if (peakTimeout !== undefined) document.defaultView!.clearTimeout(peakTimeout);
    peakTimeout = document.defaultView!.setTimeout(resetArtworkPeak, 500);
  });
  document.addEventListener("visibilitychange", resetArtworkPeak);
  reducedMotion.addEventListener("change", resetArtworkPeak);
  const createImageLoader = (image: HTMLImageElement, setLoading?: (loading: boolean) => void) => {
    let requested = "";
    let revision = 0;
    let lease: ImageLease | null = null;
    image.addEventListener("error", () => {
      image.hidden = true;
      setLoading?.(false);
    });
    image.addEventListener("load", () => {
      image.hidden = false;
      setLoading?.(false);
    });
    return (url: string | null, fallback?: string): void => {
      const next = url ?? "";
      if (next === requested) return;
      requested = next;
      const requestRevision = ++revision;
      image.hidden = true;
      image.removeAttribute("src");
      lease?.release();
      lease = null;
      setLoading?.(Boolean(next));
      if (!next) return;
      lease = images.acquire(next);
      void lease.url.then(async (objectUrl) => {
        if (revision !== requestRevision || disposed) return;
        if (!objectUrl && fallback && fallback !== next) {
          lease?.release();
          lease = images.acquire(fallback);
          objectUrl = await lease.url;
          if (revision !== requestRevision || disposed) return;
        }
        if (objectUrl) image.src = objectUrl;
        else setLoading?.(false);
      });
    };
  };
  const updateCoverImage = createImageLoader(cover, (loading) => {
    skeleton.hidden = !loading;
  });
  const updateMainCoverImage = createImageLoader(mainCover, (loading) => {
    if (mainCover.hidden) {
      resetArtworkPeak();
      if (!loading) artworkBackground.setArtwork();
    }
  });
  const updateCover = (url: string | null): void => {
    artworkFrame.hidden = !url;
    artworkStage.hidden = !url;
    updateCoverImage(url);
    updateMainCoverImage(url ? largeCoverUrl(url) : null, url ?? undefined);
  };
  const updateAvatar = createImageLoader(avatar);
  let avatarKey = "";
  let avatarRevision = 0;
  const updateTrackAvatar = (track: Track | null): void => {
    const direct = track?.avatar_url ?? "";
    const artistId = track?.id.startsWith("ym:") ? (track.artist_id ?? "") : "";
    const key = direct ? `url:${direct}` : artistId ? `yandex:${artistId}` : "";
    if (key === avatarKey) return;
    avatarKey = key;
    const revision = ++avatarRevision;
    updateAvatar(direct || null);
    if (direct || !artistId) return;
    void resolveArtistAvatar(artistId)
      .then((url) => {
        if (!disposed && avatarRevision === revision) updateAvatar(url);
      })
      .catch((error: unknown) => {
        if (avatarRevision === revision) console.warn("Artist avatar could not be resolved", error);
      });
  };
  const controls = dock.ownerDocument.createElement("div");
  controls.className = "dock-controls";
  controls.append(shuffleControl.frame, previous.frame, button, next.frame, repeatControl.frame);
  const volumeFrame = dock.ownerDocument.createElement("div");
  volumeFrame.className = "dock-volume";
  const volumeButton = new constructors.button();
  const volumeButtonFrame = dock.ownerDocument.createElement("div");
  volumeButtonFrame.className = "dock-control";
  volumeButton.variant = "navigation";
  volumeButton.size = "compact";
  volumeButton.shortcut = muteShortcuts.join(" ");
  volumeButton.addEventListener("click", toggleMute);
  const volumeIcon = new constructors.icon();
  volumeIcon.size = 32;
  volumeIcon.animateChanges = true;
  volumeButton.content = [volumeIcon];
  const volumeTrack = dock.ownerDocument.createElement("div");
  volumeTrack.className = "dock-volume-track";
  const volumeBar = new constructors.seekBar();
  volumeBar.rounded = true;
  volumeBar.behavior = volumeSliderBehavior;
  volumeBar.label = t("volumeLabel");
  volumeBar.duration = 100;
  volumeBar.addEventListener("seek", (event) => {
    setVolume((event as CustomEvent<number>).detail / 100);
  });
  volumeTrack.append(volumeBar);
  volumeButtonFrame.append(volumeButton);
  volumeFrame.append(volumeButtonFrame, volumeTrack);
  dock.append(queueFrame, seekFrame, coverFrame, controls, volumeFrame);
  const syncLike = (): void => {
    const showDislike = altHeld || disliked;
    coverFrame.toggleAttribute("data-liked", liked && !altHeld);
    coverFrame.toggleAttribute("data-disliked", showDislike);
    coverFrame.toggleAttribute("data-dislike-mode", altHeld);
    likeButton.pressed = showDislike ? disliked : liked;
    likeButton.label = t(
      showDislike ? (disliked ? "removeDislike" : "dislike") : liked ? "removeLike" : "like",
    );
    likeButton.shortcut = (
      altHeld
        ? dislikeShortcuts
        : disliked
          ? likeShortcuts
          : [...likeShortcuts, ...dislikeShortcuts]
    ).join(" ");
    likeIcon.name = showDislike
      ? disliked
        ? "broken_heart_filled"
        : "broken_heart"
      : liked
        ? "heart_filled"
        : "heart";
    likeIcon.tone = showDislike ? "danger" : "";
  };
  const setAlt = (value: boolean): void => {
    if (altHeld === value) return;
    altHeld = value;
    syncLike();
  };
  const view = dock.ownerDocument.defaultView!;
  const onKeyDown = (event: KeyboardEvent): void => {
    if (event.key === "Alt") event.preventDefault();
    setAlt(
      !dock.ownerDocument.documentElement.hasAttribute("data-layout-inspector-active") &&
        (event.altKey || event.key === "Alt"),
    );
  };
  const onKeyUp = (event: KeyboardEvent): void => {
    if (event.key === "Alt") event.preventDefault();
    setAlt(event.key === "Alt" ? false : event.altKey);
  };
  const onBlur = (): void => setAlt(false);
  view.addEventListener("keydown", onKeyDown, true);
  view.addEventListener("keyup", onKeyUp, true);
  view.addEventListener("blur", onBlur);
  let displayedTrackId: string | null = null;
  const observer = new MutationObserver(() => {
    if (!dock.isConnected) dispose();
  });
  const dispose = (): void => {
    if (disposed) return;
    disposed = true;
    avatarRevision += 1;
    observer.disconnect();
    view.removeEventListener("keydown", onKeyDown, true);
    view.removeEventListener("keyup", onKeyUp, true);
    view.removeEventListener("blur", onBlur);
    images.dispose();
    unlistenArtworkPeaks();
    resetArtworkPeak();
    document.removeEventListener("visibilitychange", resetArtworkPeak);
    reducedMotion.removeEventListener("change", resetArtworkPeak);
    main.style.removeProperty("--artwork-peak");
    main.style.removeProperty("--artwork-bass");
    main.style.removeProperty("--artwork-high");
    artworkBackground.dispose();
    artworkStage.remove();
    queueImages.clear();
  };
  observer.observe(dock.ownerDocument, { childList: true, subtree: true });
  return {
    dispose,
    updateQueue,
    updateLike: (nextLiked, nextDisliked) => {
      liked = nextLiked;
      disliked = nextDisliked;
      syncLike();
    },
    updateVolume: (volume, muted) => {
      const effective = muted ? 0 : volume;
      volumeBar.position = Math.round(effective * 100);
      const iconName = effective <= 0 ? "volume_mute" : effective >= 0.5 ? "volume_max" : "volume";
      if (volumeIcon.name !== iconName) volumeIcon.name = iconName;
      volumeIcon.tone = effective <= 0 ? "danger" : "";
      volumeButton.label = t(effective <= 0 ? "unmute" : "mute");
    },
    update: (playing, available, repeating, track) => {
      artworkPlaying = playing;
      if (!playing) resetArtworkPeak();
      updateCover(track?.thumbnail_url ?? null);
      updateTrackAvatar(track);
      if (title.textContent !== (track?.title ?? "")) title.value = track?.title ?? "";
      if (artist.textContent !== (track?.artist ?? "")) artist.value = track?.artist ?? "";
      if (mainTitle.textContent !== (track?.title ?? "")) mainTitle.value = track?.title ?? "";
      if (mainArtist.textContent !== (track?.artist ?? "")) mainArtist.value = track?.artist ?? "";
      const trackId = track?.id ?? null;
      if (trackId !== displayedTrackId) {
        displayedTrackId = trackId;
        details.classList.remove("text-appear");
        mainDetails.classList.remove("text-appear");
        if (trackId) {
          void details.offsetWidth;
          details.classList.add("text-appear");
          void mainDetails.offsetWidth;
          mainDetails.classList.add("text-appear");
        }
      }
      button.disabled = !available;
      previous.button.disabled = !available;
      next.button.disabled = !available;
      shuffleControl.button.disabled = !available;
      repeatControl.button.disabled = !available;
      repeatControl.button.pressed = repeating;
      repeatControl.button.label = t(repeating ? "disableRepeat" : "repeat");
      button.label = t(playing ? "pause" : "play");
      button.pressed = playing;
      icon.name = playing ? "pause" : "play";
    },
    updateSeek: (positionMs, durationMs, loading) => {
      const elapsedText = formatPlaybackTime(Math.max(0, positionMs));
      const durationText = formatPlaybackTime(Math.max(0, durationMs));
      if (elapsed.textContent !== elapsedText) elapsed.value = elapsedText;
      if (duration.textContent !== durationText) duration.value = durationText;
      seekBar.loading = loading;
      seekBar.duration = durationMs;
      seekBar.position = positionMs;
    },
    animatePress: () => button.animatePress(),
    animateMute: () => volumeButton.animatePress(),
    animateSkip: (direction) => (direction === -1 ? previous : next).button.animatePress(),
    animateMode: (mode) =>
      (mode === "shuffle" ? shuffleControl : repeatControl).button.animatePress(),
  };
}
