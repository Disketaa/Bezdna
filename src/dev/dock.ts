import {
  playbackShortcuts,
  previousTrackShortcuts,
  nextTrackShortcuts,
  shuffleShortcuts,
  repeatShortcuts,
} from "../core/shortcuts";
import { t } from "../core/i18n";
import { BezdnaButton } from "../ui/primitives/button";
import { BezdnaSeekBar } from "../ui/primitives/seek-bar";
import { BezdnaIcon } from "../ui/primitives/icon";

export function mountDockPlayback(
  dock: HTMLElement,
  toggle: () => void,
  skip: (direction: -1 | 1) => void,
  shuffle: () => void,
  repeat: () => void,
  seek: (positionMs: number) => void,
): {
  update: (playing: boolean, available: boolean, repeating: boolean) => void;
  animatePress: () => void;
  animateSkip: (direction: -1 | 1) => void;
  animateMode: (mode: "shuffle" | "repeat") => void;
  updateSeek: (positionMs: number, durationMs: number) => void;
} {
  const button = new BezdnaButton();
  button.variant = "playback";
  button.shortcut = playbackShortcuts.join(" ");
  const icon = new BezdnaIcon();
  icon.size = 24;
  button.content = [icon];
  button.addEventListener("pointerdown", (event) => {
    if (event.pointerType === "mouse") event.preventDefault();
  });
  button.addEventListener("click", toggle);
  const createSkip = (direction: -1 | 1): { frame: HTMLElement; button: BezdnaButton } => {
    const frame = dock.ownerDocument.createElement("div");
    frame.className = "dock-control";
    const control = new BezdnaButton();
    control.variant = "navigation";
    control.size = "compact";
    control.shortcut = (direction === -1 ? previousTrackShortcuts : nextTrackShortcuts).join(" ");
    control.label = t(direction === -1 ? "previousTrack" : "nextTrack");
    const glyph = new BezdnaIcon();
    glyph.name = direction === -1 ? "previous" : "next";
    glyph.size = 24;
    control.content = [glyph];
    control.addEventListener("pointerdown", (event) => {
      if (event.pointerType === "mouse") event.preventDefault();
    });
    control.addEventListener("click", () => skip(direction));
    frame.append(control);
    return { frame, button: control };
  };
  const previous = createSkip(-1);
  const next = createSkip(1);
  const createMode = (mode: "shuffle" | "repeat") => {
    const frame = dock.ownerDocument.createElement("div");
    frame.className = "dock-control";
    const control = new BezdnaButton();
    control.variant = "navigation";
    control.size = "compact";
    control.shortcut = (mode === "shuffle" ? shuffleShortcuts : repeatShortcuts).join(" ");
    control.label = t(mode === "shuffle" ? "shuffleQueue" : "repeat");
    const glyph = new BezdnaIcon();
    glyph.name = mode === "shuffle" ? "shuffle" : "loop";
    glyph.size = 24;
    control.content = [glyph];
    control.addEventListener("pointerdown", (event) => {
      if (event.pointerType === "mouse") event.preventDefault();
    });
    control.addEventListener("click", mode === "shuffle" ? shuffle : repeat);
    frame.append(control);
    return { frame, button: control };
  };
  const shuffleControl = createMode("shuffle");
  const repeatControl = createMode("repeat");
  const seekFrame = dock.ownerDocument.createElement("div");
  seekFrame.className = "dock-seek";
  const seekBar = new BezdnaSeekBar();
  seekBar.label = t("seekPosition");
  seekBar.duration = 0;
  seekBar.addEventListener("seek", (event) => seek((event as CustomEvent<number>).detail));
  seekFrame.append(seekBar);
  dock.append(
    seekFrame,
    shuffleControl.frame,
    previous.frame,
    button,
    next.frame,
    repeatControl.frame,
  );
  return {
    update: (playing, available, repeating) => {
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
    updateSeek: (positionMs, durationMs) => {
      seekBar.duration = durationMs;
      seekBar.position = positionMs;
    },
    animatePress: () => button.animatePress(),
    animateSkip: (direction) => (direction === -1 ? previous : next).button.animatePress(),
    animateMode: (mode) =>
      (mode === "shuffle" ? shuffleControl : repeatControl).button.animatePress(),
  };
}
