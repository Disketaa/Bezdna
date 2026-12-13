export const playbackShortcuts = ["Space", "K"] as const;
export const previousTrackShortcuts = ["ArrowLeft"] as const;
export const nextTrackShortcuts = ["ArrowRight"] as const;
export const seekBackwardShortcuts = ["A", "J"] as const;
export const seekForwardShortcuts = ["D", "L"] as const;
export const shuffleShortcuts = ["O"] as const;
export const repeatShortcuts = ["P"] as const;
export const queueScrollLeftShortcuts = ["Shift+A", "Shift+ArrowLeft"] as const;
export const queueScrollRightShortcuts = ["Shift+D", "Shift+ArrowRight"] as const;
export const clearQueueShortcuts = ["Delete"] as const;
export const queueStartShortcuts = ["Alt+A", "Alt+ArrowLeft"] as const;
export const queueEndShortcuts = ["Alt+D", "Alt+ArrowRight"] as const;
export const toggleQueueShortcuts = ["Q"] as const;
export const showCurrentTrackShortcuts = ["Alt+ArrowUp", "Alt+W"] as const;
export const volumeUpShortcuts = ["W", "ArrowUp"] as const;
export const volumeDownShortcuts = ["S", "ArrowDown"] as const;
export const muteShortcuts = ["M"] as const;
export const likeShortcuts = ["F"] as const;
export const dislikeShortcuts = ["Alt+F"] as const;
export const layoutInspectorShortcuts = ["F1"] as const;

export function matchesShortcut(event: KeyboardEvent, shortcuts: readonly string[]): boolean {
  return shortcuts.some((shortcut) => {
    const parts = shortcut.split("+");
    const key = parts.pop();
    const modifiers = new Set(parts);
    return (
      event.ctrlKey === modifiers.has("Control") &&
      event.altKey === modifiers.has("Alt") &&
      event.shiftKey === modifiers.has("Shift") &&
      event.metaKey === modifiers.has("Meta") &&
      (event.code === key ||
        event.key.toLowerCase() === key?.toLowerCase() ||
        (key?.length === 1 && event.code === `Key${key.toUpperCase()}`))
    );
  });
}
