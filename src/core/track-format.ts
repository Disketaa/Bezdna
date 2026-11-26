const WIDE_DASH = "\\u2012-\\u2015\\u2212\\uFF0D";
const HYPHEN = "-\\u2010\\u2011";
const SEP = `(?:\\s*[${WIDE_DASH}]+\\s*|\\s+[${HYPHEN}]+\\s*|\\s*[${HYPHEN}]+\\s+|\\s+[:|]\\s+)`;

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
