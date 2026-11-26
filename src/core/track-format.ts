const WIDE_DASH = "\\u2012-\\u2015\\u2212\\uFF0D";
const HYPHEN = "-\\u2010\\u2011";
const SEP = `(?:\\s*[${WIDE_DASH}]+\\s*|\\s+[${HYPHEN}]+\\s*|\\s*[${HYPHEN}]+\\s+|\\s+[:|]\\s+)`;
const ACCENT_SEGMENT =
  /\((?:[^()]|\([^()]*\))*\)|\[(?:[^[\]]|\[[^[\]]*\])*\]|\{(?:[^{}]|\{[^{}]*\})*\}|(?<=^|[\s,;/])(?:featuring|featured|feat|ft)\.?(?=\s|$).*/gi;

function escapeRegExp(value: string): string {
  return value.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

/**
 * Strips a leading or trailing author prefix/suffix separated by a dash or delimiter
 * (case-insensitively), keeping the original title if stripping would leave it empty.
 */
export function formatTrackTitle(title: string, author?: string | null): string {
  const rawTitle = title.trim();
  const rawAuthor = (author ?? "").trim();
  if (!rawTitle || !rawAuthor) return rawTitle;

  const authorPattern = rawAuthor
    .split(/\s+/)
    .map(escapeRegExp)
    .join("\\s+");

  const leading = new RegExp(`^${authorPattern}${SEP}`, "iu");
  const trailing = new RegExp(`${SEP}${authorPattern}$`, "iu");

  let cleaned = rawTitle.replace(leading, "").trim();
  cleaned = cleaned.replace(trailing, "").trim();

  return cleaned || rawTitle;
}

/**
 * Formats a track title into `target`, wrapping `(...)`, `[...]`, `{...}`,
 * and `ft.`/`feat.`/`featured`/`featuring` segments in `.track-title-accent` spans.
 */
export function renderTrackTitle(
  target: HTMLElement | null,
  title: string,
  author?: string | null,
): void {
  if (!target) return;
  const formatted = formatTrackTitle(title, author);
  if (!formatted) {
    target.textContent = "";
    return;
  }

  ACCENT_SEGMENT.lastIndex = 0;
  let match = ACCENT_SEGMENT.exec(formatted);
  if (!match) {
    target.textContent = formatted;
    return;
  }

  const nodes: Node[] = [];
  let cursor = 0;
  while (match) {
    if (match.index > cursor) {
      nodes.push(document.createTextNode(formatted.slice(cursor, match.index)));
    }
    const span = document.createElement("span");
    span.className = "track-title-accent";
    span.textContent = match[0];
    nodes.push(span);
    cursor = match.index + match[0].length;
    match = ACCENT_SEGMENT.exec(formatted);
  }
  if (cursor < formatted.length) {
    nodes.push(document.createTextNode(formatted.slice(cursor)));
  }
  target.replaceChildren(...nodes);
}
