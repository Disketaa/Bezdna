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
