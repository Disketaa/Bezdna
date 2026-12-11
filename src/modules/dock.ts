import {
  playbackShortcuts,
  previousTrackShortcuts,
  nextTrackShortcuts,
  shuffleShortcuts,
  repeatShortcuts,
} from "../core/shortcuts";
import { t } from "../core/i18n";
import type { BezdnaButton } from "../ui/primitives/button";
import type { BezdnaSeekBar } from "../ui/primitives/seek-bar";
import type { BezdnaIcon } from "../ui/primitives/icon";
import type { BezdnaSkeleton } from "../ui/primitives/skeleton";
import type { BezdnaText } from "../ui/primitives/text";
import type { Track } from "../core/ipc";

export function mountDockPlayback(
  constructors: {
    button: typeof BezdnaButton;
    icon: typeof BezdnaIcon;
    seekBar: typeof BezdnaSeekBar;
    text: typeof BezdnaText;
    skeleton: typeof BezdnaSkeleton;
  },
  dock: HTMLElement,
  toggle: () => void,
  skip: (direction: -1 | 1) => void,
  shuffle: () => void,
  repeat: () => void,
  seek: (positionMs: number) => void,
  fetchImage: (url: string) => Promise<ArrayBuffer>,
  resolveArtistAvatar: (artistId: string) => Promise<string | null>,
): {
  update: (playing: boolean, available: boolean, repeating: boolean, track: Track | null) => void;
  animatePress: () => void;
  animateSkip: (direction: -1 | 1) => void;
  animateMode: (mode: "shuffle" | "repeat") => void;
  updateSeek: (positionMs: number, durationMs: number, loading: boolean) => void;
} {
  const button = new constructors.button();
  button.variant = "playback";
  button.shortcut = playbackShortcuts.join(" ");
  const icon = new constructors.icon();
  icon.size = 24;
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
    glyph.size = 24;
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
  seekBar.label = t("seekPosition");
  seekBar.duration = 0;
  seekBar.addEventListener("seek", (event) => seek((event as CustomEvent<number>).detail));
  seekFrame.append(seekBar);
  const coverFrame = dock.ownerDocument.createElement("div");
  coverFrame.className = "dock-cover";
  const artworkFrame = dock.ownerDocument.createElement("div");
  artworkFrame.className = "dock-artwork-frame";
  artworkFrame.hidden = true;
  const skeleton = new constructors.skeleton();
  skeleton.hidden = true;
  const cover = dock.ownerDocument.createElement("img");
  cover.className = "dock-artwork";
  cover.alt = "";
  cover.hidden = true;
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
  titleFrame.append(title);
  artistFrame.append(artistLabel, avatar);
  details.append(titleFrame, artistFrame);
  artworkFrame.append(skeleton, cover);
  coverFrame.append(artworkFrame, details);
  const createImageLoader = (image: HTMLImageElement, setLoading?: (loading: boolean) => void) => {
    let requested = "";
    let revision = 0;
    let objectUrl: string | null = null;
    image.addEventListener("error", () => {
      image.hidden = true;
      setLoading?.(false);
    });
    image.addEventListener("load", () => {
      image.hidden = false;
      setLoading?.(false);
    });
    return (url: string | null): void => {
      const next = url ?? "";
      if (next === requested) return;
      requested = next;
      const requestRevision = ++revision;
      image.hidden = true;
      image.removeAttribute("src");
      if (objectUrl) URL.revokeObjectURL(objectUrl);
      objectUrl = null;
      setLoading?.(Boolean(next));
      if (!next) return;
      void fetchImage(next)
        .then((bytes) => {
          if (revision !== requestRevision || !coverFrame.isConnected) return;
          objectUrl = URL.createObjectURL(new Blob([bytes]));
          image.src = objectUrl;
        })
        .catch((error: unknown) => {
          if (revision === requestRevision) {
            setLoading?.(false);
            console.warn("Track image could not be loaded", error);
          }
        });
    };
  };
  const updateCoverImage = createImageLoader(cover, (loading) => {
    skeleton.hidden = !loading;
  });
  const updateCover = (url: string | null): void => {
    artworkFrame.hidden = !url;
    updateCoverImage(url);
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
        if (avatarRevision === revision) updateAvatar(url);
      })
      .catch((error: unknown) => {
        if (avatarRevision === revision) console.warn("Artist avatar could not be resolved", error);
      });
  };
  const controls = dock.ownerDocument.createElement("div");
  controls.className = "dock-controls";
  controls.append(shuffleControl.frame, previous.frame, button, next.frame, repeatControl.frame);
  dock.append(seekFrame, coverFrame, controls);
  let displayedTrackId: string | null = null;
  return {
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
      seekBar.loading = loading;
      seekBar.duration = durationMs;
      seekBar.position = positionMs;
    },
    animatePress: () => button.animatePress(),
    animateSkip: (direction) => (direction === -1 ? previous : next).button.animatePress(),
    animateMode: (mode) =>
      (mode === "shuffle" ? shuffleControl : repeatControl).button.animatePress(),
  };
}
