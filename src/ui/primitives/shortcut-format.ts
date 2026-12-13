export function formatShortcut(shortcut: string): string {
  return shortcut
    .split("+")
    .map(
      (part) =>
        ({
          Control: "Ctrl",
          ArrowLeft: "\u2190",
          ArrowRight: "\u2192",
          ArrowUp: "\u2191",
          ArrowDown: "\u2193",
        })[part] ?? part,
    )
    .join(" + ");
}
