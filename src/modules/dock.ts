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
import type { Track } from "../core/ipc";
import type { BezdnaQueueStrip, QueueStripItem } from "../ui/components/queue-strip";
import type { PlaybackEntry } from "../core/playback-queue";
import { createImageLoader, type ImageResources, type ImageLease } from "./image-resources";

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
  toggle: () => void,
  skip: (direction: -1 | 1) => void,
  shuffle: () => void,
  repeat: () => void,
  seek: (positionMs: number) => void,
  selectQueueEntry: (id: string) => void,
  setVolume: (volume: number) => void,
  toggleMute: () => void,
  images: ImageResources,
  resolveArtistAvatar: (artistId: string) => Promise<string | null>,
  toggleLike: (dislike: boolean) => void,
  setArtworkWidth: (width: number | null) => void,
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
  elapsedFrame.className = "dock-queue-time dock-elapsed";
  const elapsedDigits: { frame: HTMLElement; text: BezdnaText }[] = [];
  const updateElapsed = (value: string): void => {
    elapsedFrame.setAttribute("aria-label", value);
    while (elapsedDigits.length < value.length) {
      const frame = dock.ownerDocument.createElement("span");
      frame.setAttribute("aria-hidden", "true");
      const text = new constructors.text();
      frame.append(text);
      elapsedFrame.prepend(frame);
      elapsedDigits.unshift({ frame, text });
    }
    while (elapsedDigits.length > value.length) elapsedDigits.shift()?.frame.remove();
    for (const [index, digit] of elapsedDigits.entries()) {
      const character = value[index] ?? "";
      if (digit.text.textContent === character) continue;
      digit.frame.classList.remove("dock-digit-appear");
      digit.text.value = character;
      void digit.frame.offsetWidth;
      digit.frame.classList.add("dock-digit-appear");
    }
  };
  updateElapsed("0:00");
  const queueContent = dock.ownerDocument.createElement("div");
  queueContent.className = "dock-queue-content";
  const queueStrip = new constructors.queueStrip();
  queueStrip.playLabel = t("playCard");
  queueStrip.addEventListener("queue-select", (event) =>
    selectQueueEntry((event as CustomEvent<string>).detail),
  );
  queueContent.append(queueStrip);
  let observedCard: Element | null = null;
  const queueResize = new ResizeObserver(() => {
    if (!observedCard) return;
    const gap = Number.parseFloat(getComputedStyle(queueStrip).columnGap) || 0;
    setArtworkWidth(observedCard.getBoundingClientRect().width * 2 + gap);
  });
  const observeQueueCard = (): void => {
    const card = queueStrip.querySelector(".queue-strip-card");
    if (card === observedCard) return;
    queueResize.disconnect();
    observedCard = card;
    if (card) queueResize.observe(card);
    else setArtworkWidth(null);
  };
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
    observeQueueCard();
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
  const coverImage = createImageLoader(images, cover, (loading) => {
    skeleton.hidden = !loading;
  });
  const updateCover = (url: string | null): void => {
    artworkFrame.hidden = !url;
    coverImage.update(url);
  };
  const avatarImage = createImageLoader(images, avatar);
  let avatarKey = "";
  let avatarRevision = 0;
  const updateTrackAvatar = (track: Track | null): void => {
    const direct = track?.avatar_url ?? "";
    const artistId = track?.id.startsWith("ym:") ? (track.artist_id ?? "") : "";
    const key = direct ? `url:${direct}` : artistId ? `yandex:${artistId}` : "";
    if (key === avatarKey) return;
    avatarKey = key;
    const revision = ++avatarRevision;
    avatarImage.update(direct || null);
    if (direct || !artistId) return;
    void resolveArtistAvatar(artistId)
      .then((url) => {
        if (!disposed && avatarRevision === revision) avatarImage.update(url);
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
    coverImage.dispose();
    queueResize.disconnect();
    avatarImage.dispose();
    for (const image of queueImages.values()) image.lease.release();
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
      updateCover(track?.thumbnail_url ?? null);
      updateTrackAvatar(track);
      if (title.textContent !== (track?.title ?? "")) title.value = track?.title ?? "";
      if (artist.textContent !== (track?.artist ?? "")) artist.value = track?.artist ?? "";
      const trackId = track?.id ?? null;
      if (trackId !== displayedTrackId) {
        displayedTrackId = trackId;
        details.classList.remove("text-appear");
        if (trackId) {
          void details.offsetWidth;
          details.classList.add("text-appear");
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
      updateElapsed(elapsedText);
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
