import { t } from "./i18n";
import type { NotificationPayload } from "./notifications";
import {
  clearQueueShortcuts,
  dislikeShortcuts,
  likeShortcuts,
  muteShortcuts,
  nextTrackShortcuts,
  playbackShortcuts,
  previousTrackShortcuts,
  repeatShortcuts,
  seekBackwardShortcuts,
  seekForwardShortcuts,
  showCurrentTrackShortcuts,
  shuffleShortcuts,
  toggleQueueShortcuts,
  volumeDownShortcuts,
  volumeUpShortcuts,
} from "./shortcuts";

export type ActionId =
  | "play"
  | "pause"
  | "previous"
  | "next"
  | "seekBackward"
  | "seekForward"
  | "volume"
  | "mute"
  | "unmute"
  | "shuffle"
  | "repeat"
  | "like"
  | "dislike"
  | "queueAdd"
  | "queueRemove"
  | "queueReorder"
  | "queueClear"
  | "queueVisibility"
  | "queueShowCurrent"
  | "playlistStarted"
  | "diveToggle"
  | "settingsUpdated";

export interface ActionTooltipState {
  active?: boolean;
  armed?: boolean;
  muted?: boolean;
  collapsed?: boolean;
}

export interface ActionContext {
  active?: boolean;
  volume?: number;
  muted?: boolean;
  collapsed?: boolean;
  error?: boolean;
  message?: string;
}

export interface ActionDefinition {
  readonly id: ActionId;
  readonly shortcuts?: readonly string[];
  readonly tooltip: (state?: ActionTooltipState) => string;
  readonly notification?: (context?: ActionContext) => NotificationPayload;
}

export function volumeIconName(
  volume: number,
  muted: boolean,
): "volume_mute" | "volume" | "volume_max" {
  const effective = muted ? 0 : volume;
  return effective <= 0 ? "volume_mute" : effective >= 0.5 ? "volume_max" : "volume";
}

export const actionDefinitions: Record<ActionId, ActionDefinition> = {
  play: {
    id: "play",
    shortcuts: playbackShortcuts,
    tooltip: () => t("play"),
    notification: (context) =>
      context?.error
        ? { message: t("actionFailed"), icon: "play", tone: "error" }
        : { message: t("playback"), icon: "play", tone: "info" },
  },
  pause: {
    id: "pause",
    shortcuts: playbackShortcuts,
    tooltip: () => t("pause"),
    notification: (context) =>
      context?.error
        ? { message: t("actionFailed"), icon: "pause", tone: "error" }
        : { message: t("pause"), icon: "pause", tone: "info" },
  },
  previous: {
    id: "previous",
    shortcuts: previousTrackShortcuts,
    tooltip: () => t("previousTrack"),
    notification: () => ({ message: t("previousTrack"), icon: "previous", tone: "info" }),
  },
  next: {
    id: "next",
    shortcuts: nextTrackShortcuts,
    tooltip: () => t("nextTrack"),
    notification: () => ({ message: t("nextTrack"), icon: "next", tone: "info" }),
  },
  seekBackward: {
    id: "seekBackward",
    shortcuts: seekBackwardShortcuts,
    tooltip: () => t("seekPosition"),
    notification: (context) =>
      context?.error
        ? { message: t("actionFailed"), icon: "previous", tone: "error" }
        : { message: t("seekPosition"), icon: "previous", tone: "info" },
  },
  seekForward: {
    id: "seekForward",
    shortcuts: seekForwardShortcuts,
    tooltip: () => t("seekPosition"),
    notification: (context) =>
      context?.error
        ? { message: t("actionFailed"), icon: "next", tone: "error" }
        : { message: t("seekPosition"), icon: "next", tone: "info" },
  },
  volume: {
    id: "volume",
    shortcuts: [...volumeUpShortcuts, ...volumeDownShortcuts],
    tooltip: () => t("volumeLabel"),
    notification: (context) => {
      const muted = Boolean(context?.muted);
      const volume = context?.volume ?? 0;
      const percent = Math.round(volume * 100);
      return {
        message: muted ? t("muted") : t("volume", { value: percent }),
        icon: volumeIconName(volume, muted),
        tone: "info",
        mergeKey: "volume",
      };
    },
  },
  mute: {
    id: "mute",
    shortcuts: muteShortcuts,
    tooltip: (state) => t(state?.muted ? "unmute" : "mute"),
    notification: (context) =>
      actionDefinitions.volume.notification!({ volume: context?.volume, muted: true }),
  },
  unmute: {
    id: "unmute",
    shortcuts: muteShortcuts,
    tooltip: () => t("mute"),
    notification: (context) =>
      actionDefinitions.volume.notification!({ volume: context?.volume, muted: false }),
  },
  shuffle: {
    id: "shuffle",
    shortcuts: shuffleShortcuts,
    tooltip: () => t("shuffleQueue"),
    notification: (context) =>
      context?.error
        ? { message: t("actionFailed"), icon: "shuffle", tone: "error" }
        : { message: t("queueShuffled"), icon: "shuffle", tone: "info" },
  },
  repeat: {
    id: "repeat",
    shortcuts: repeatShortcuts,
    tooltip: (state) => t(state?.active ? "disableRepeat" : "repeat"),
    notification: (context) => ({
      message: t(context?.active ? "repeatOn" : "repeatOff"),
      icon: "loop",
      tone: "info",
    }),
  },
  like: {
    id: "like",
    shortcuts: likeShortcuts,
    tooltip: (state) => t(state?.active ? "removeLike" : "like"),
    notification: (context) => {
      if (context?.error) {
        return { message: t("actionFailed"), icon: "heart", tone: "error" };
      }
      const active = Boolean(context?.active);
      return {
        message: t(active ? "trackLiked" : "likeRemoved"),
        icon: active ? "heart_filled" : "heart",
        tone: active ? "success" : "info",
      };
    },
  },
  dislike: {
    id: "dislike",
    shortcuts: dislikeShortcuts,
    tooltip: (state) => t(state?.active ? "removeDislike" : "dislike"),
    notification: (context) => {
      if (context?.error) {
        return { message: t("actionFailed"), icon: "broken_heart", tone: "error" };
      }
      const active = Boolean(context?.active);
      return {
        message: t(active ? "trackDisliked" : "dislikeRemoved"),
        icon: active ? "broken_heart_filled" : "broken_heart",
        tone: "error",
      };
    },
  },
  queueAdd: {
    id: "queueAdd",
    tooltip: () => t("addQueue"),
    notification: (context) =>
      context?.error
        ? { message: t("actionFailed"), icon: "send", tone: "error" }
        : { message: t("addedQueue"), icon: "send", tone: "success" },
  },
  queueRemove: {
    id: "queueRemove",
    tooltip: () => t("removeFromQueueTooltip"),
    notification: (context) =>
      context?.error
        ? { message: t("actionFailed"), icon: "trash", tone: "error" }
        : { message: t("queueCleared"), icon: "trash", tone: "error" },
  },
  queueReorder: {
    id: "queueReorder",
    tooltip: () => t("queueReordered"),
    notification: (context) =>
      context?.error
        ? { message: t("actionFailed"), icon: "shuffle", tone: "error" }
        : {
            message: t("queueReordered"),
            icon: "shuffle",
            tone: "info",
            mergeKey: "queue-reorder",
          },
  },
  queueClear: {
    id: "queueClear",
    shortcuts: clearQueueShortcuts,
    tooltip: (state) => t(state?.armed ? "confirmClearQueue" : "clearQueue"),
    notification: (context) =>
      context?.error
        ? { message: t("actionFailed"), icon: "thick_trash_filled", tone: "error" }
        : { message: t("queueCleared"), icon: "trash", tone: "error" },
  },
  queueVisibility: {
    id: "queueVisibility",
    shortcuts: toggleQueueShortcuts,
    tooltip: (state) => t(state?.collapsed ? "revealQueue" : "hideQueue"),
    notification: (context) => ({
      message: t(context?.collapsed ? "queueHidden" : "queueShown"),
      icon: context?.collapsed ? "thick_chevron_down" : "thick_chevron_up",
      tone: "info",
      mergeKey: "queue-visibility",
    }),
  },
  queueShowCurrent: {
    id: "queueShowCurrent",
    shortcuts: showCurrentTrackShortcuts,
    tooltip: () => t("queueCurrentTrack"),
  },
  playlistStarted: {
    id: "playlistStarted",
    tooltip: () => t("playTracks"),
    notification: () => ({ message: t("playlistStarted"), icon: "profile", tone: "info" }),
  },
  diveToggle: {
    id: "diveToggle",
    tooltip: (state) => t(state?.active ? "diveOn" : "diveOff"),
    notification: (context) =>
      context?.error
        ? { message: t("diveError"), icon: "trash", tone: "error" }
        : {
            message: t(context?.active ? "diveOn" : "diveOff"),
            icon: "signal",
            tone: context?.active ? "success" : "info",
          },
  },
  settingsUpdated: {
    id: "settingsUpdated",
    tooltip: () => t("settings"),
    notification: (context) =>
      context?.error
        ? { message: t("actionFailed"), icon: "signal", tone: "error" }
        : {
            message: context?.message ?? t("settingsUpdated"),
            icon: "signal",
            tone: "info",
            mergeKey: "settings-updated",
          },
  },
};

export function getActionTooltip(
  id: ActionId,
  state?: ActionTooltipState,
): { label: string; shortcuts: string } {
  const def = actionDefinitions[id];
  return { label: def.tooltip(state), shortcuts: (def.shortcuts ?? []).join(" ") };
}

export function getActionNotification(
  id: ActionId,
  context?: ActionContext,
): NotificationPayload | null {
  return actionDefinitions[id].notification?.(context) ?? null;
}
