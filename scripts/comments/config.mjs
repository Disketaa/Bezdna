/* Shared configuration for the Bezdna comment toolchain.
All tools (scanner, linter, formatter, audit) read from here. */

import { join } from "node:path";

const root = process.cwd();

const LANGUAGES = {
  typescript: { exts: [".ts", ".tsx", ".js", ".mjs"], parser: "typescript" },
  rust: { exts: [".rs"], parser: "rust" },
  css: { exts: [".css"], parser: "css" },
  python: { exts: [".py"], parser: "python" },
  powershell: { exts: [".ps1", ".psm1"], parser: "powershell" },
  toml: { exts: [".toml"], parser: "toml" },
  yaml: { exts: [".yaml", ".yml"], parser: "yaml" },
  jsonc: { exts: [".jsonc"], parser: "jsonc" },
  html: { exts: [".html", ".htm"], parser: "html" },
};

export const RULES = {
  C001: { id: "C001", name: "cyrillic-in-comments", severity: "error" },
  C002: { id: "C002", name: "encoding-corruption", severity: "error" },
  C003: { id: "C003", name: "noncanonical-shape", severity: "error" },
  C004: { id: "C004", name: "trailing-comment", severity: "error" },
  C005: { id: "C005", name: "comment-length-budget", severity: "warning" },
  C006: { id: "C006", name: "split-comment", severity: "error" },
  C007: { id: "C007", name: "todo-inventory", severity: "informational" },
  C008: { id: "C008", name: "decorative-comment", severity: "error" },
  C009: { id: "C009", name: "noncanonical-syntax", severity: "error" },
  C010: { id: "C010", name: "comment-line-width", severity: "error" },
};

export const COMMENT_STYLE = { printWidth: 100, headerMaxLines: 3 };

export const FORMATTER_LANGUAGES = new Set(["typescript", "rust", "css"]);

export function isPlainCommentProse(text) {
  return (
    /^\p{L}[\p{L}\p{M}\d ',.;:!?()’-]*$/u.test(text) &&
    !/ {2,}|\([\d-]|\d\s*-\s*\d|\b\d+(?:\.\d+)? *(?:ms|Hz|dB)\b|\b[a-z]+[A-Z]\w*/.test(text)
  );
}

export function rustdocLineMarker(source, comment) {
  if (comment.kind !== "line" || !comment.doc || !source) return null;
  const marker = source.slice(comment.start, comment.start + 3);
  return marker === "//!" || (marker === "///" && source[comment.start + 3] !== "/")
    ? marker
    : null;
}

export function simpleRustdocLine(text) {
  return /^ ?\p{L}/u.test(text) && isPlainCommentProse(text.trim()) && !/[ \t]$/.test(text);
}

export const C_STYLE_LANGUAGES = new Set([...FORMATTER_LANGUAGES, "jsonc"]);

export const DEFAULT_BUDGET = {
  typescript: 3,
  rust: 3,
  css: 6,
  python: 3,
  powershell: 3,
  toml: 6,
  yaml: 6,
  jsonc: 3,
  html: 6,
};

// Source discovery targets (first-party source only).
export const SOURCE_TARGETS = [
  join(root, "src"),
  join(root, "src-tauri", "src"),
  join(root, "scripts"),
];

// Excluded directories (generated, vendored, dependency, build).
export const EXCLUDED_DIRS = new Set([
  "node_modules",
  "dist",
  "build",
  "out",
  "coverage",
  "target",
  "vendor",
  "vendored",
  "generated",
  "gen",
  ".git",
  ".cache",
]);

// Ignored files.
const IGNORED_FILES = new Set([]);

// Cyrillic character range (C001).
export const CYRILLIC_RE = /[а-яА-ЯёЁ]/;

/* Unresolved work markers. The look-around avoids matching inventory labels
such as "TODO/FIXME/XXX" that merely list the markers. */
export const UNRESOLVED_RE = /(?:^|[\s(\[#])(?:TODO|FIXME|XXX)(?=[\s:(!\[])/;

/* Encoding corruption: mojibake / double-encoded UTF-8 signals (C002).
Confident patterns: replacement char, common double-encoded sequences. */
export const ENCODING_CORRUPTION_CONFIDENT = [
  /\ufffd/,
  /Ã©|Ã¨|Ã¨|Ã¦|Ã¸|Ã¹|Ã»|Ã¼|Ã¿|Ã‚|Ãƒ|Ã„|Ã…|Ã†|Ã‡|Ãˆ|Ã‰|ÃŠ|Ã‹|ÃŒ|Ã|ÃŽ|Ã|Ã|Ã‘|Ã’|Ã“|Ã”|Ã•|Ã–|Ã—|Ã˜|Ã™|Ãš|Ã›|Ãœ|Ã|ÃŸ|Ã€|Ã|Ã|Ã|Ã|Ã|Ã|Ã|Ã|Ã|Ã|Ã|Ã|Ã|Ã|Ã|Ã|Ã|Ã|Ã|Ã|Ã|Ã|Ã|Ã|Ã|Ã|Ã|Ã|Ã|Ã|Ã/i,
];

// Less confident encoding signals (warnings only).
export const ENCODING_CORRUPTION_UNCERTAIN = [
  /Ã|Â|Æ|Ç|È|É|Ê|Ë|Ì|Í|Î|Ï|Ð|Ñ|Ò|Ó|Ô|Õ|Ö|×|Ø|Ù|Ú|Û|Ü|Ý|Þ|ß/,
];

// Stop words for lexical overlap (audit). Ignored when computing overlap scores.
const STOP_WORDS = new Set([
  "a",
  "an",
  "the",
  "this",
  "that",
  "these",
  "those",
  "it",
  "its",
  "we",
  "our",
  "you",
  "your",
  "and",
  "or",
  "of",
  "to",
  "in",
  "on",
  "for",
  "from",
  "by",
  "is",
  "are",
  "be",
  "as",
  "at",
  "with",
  "into",
  "so",
  "if",
  "then",
  "than",
  "but",
  "not",
  "no",
  "one",
  "two",
  "any",
  "all",
  "each",
  "every",
  "more",
  "less",
  "very",
  "just",
  "only",
  "also",
  "now",
  "new",
  "old",
  "here",
  "there",
  "can",
  "could",
  "would",
  "should",
  "may",
  "might",
  "must",
  "shall",
  "will",
  "do",
  "does",
  "did",
  "done",
  "has",
  "have",
  "had",
  "having",
]);

// Code keywords that should not count as meaningful overlap.
const CODE_WORDS = new Set([
  // JavaScript/TypeScript
  "const",
  "let",
  "var",
  "function",
  "return",
  "export",
  "default",
  "class",
  "interface",
  "type",
  "enum",
  "import",
  "from",
  "async",
  "await",
  "true",
  "false",
  "null",
  "undefined",
  "this",
  "super",
  "new",
  "void",
  "string",
  "number",
  "boolean",
  "readonly",
  "private",
  "public",
  "protected",
  "if",
  "else",
  "for",
  "of",
  "in",
  "while",
  "switch",
  "case",
  "break",
  "continue",
  "throw",
  "try",
  "catch",
  "finally",
  "yield",
  "delete",
  "typeof",
  "instanceof",
  // Rust
  "fn",
  "mut",
  "pub",
  "struct",
  "impl",
  "trait",
  "use",
  "mod",
  "crate",
  "self",
  "Self",
  "Some",
  "None",
  "Ok",
  "Err",
  "Result",
  "Option",
  "where",
  "match",
  "loop",
  "const",
  "static",
  "unsafe",
  "async",
  "await",
]);

// Protection patterns: comments that must not be linted for length/shape.
export const PROTECT_PATTERNS = [
  // License / copyright headers (first lines of file).
  /copyright/i,
  /license/i,
  /spdx/i,
  /permission is hereby granted/i,
  // Compiler / linter / formatter directives.
  /^\s*eslint-/i,
  /^\s*@ts-/i,
  /^\s*ts-ignore/i,
  /^\s*ts-expect-error/i,
  /^\s*clippy::/i,
  /^\s*rustfmt::/i,
  // Rustdoc / JSDoc markers (protected as documentation).
  /^\s*\*\*/,
  // SAFETY / lock-order / invariant explanations.
  /SAFETY/i,
  /lock.order/i,
  /lock order/i,
  /invariant/i,
  /transaction.guard/i,
  /cancellation/i,
  /must.never/i,
  /never.block/i,
  // Mathematical formulas, units, domain constants.
  /\(10\^\(gain_db/i,
  /LUFS|dBTP|true.peak|headroom/i,
  /log10\(/i,
  // Compatibility / provider workarounds.
  /workaround/i,
  /fallback/i,
  /compatibility/i,
  // Examples, code fences, documentation links.
  /```/,
  /http:\/\/|https:\/\//,
];

// Overlap thresholds for audit redundancy signal.
export const OVERLAP_HIGH = 0.6;
export const OVERLAP_MEDIUM = 0.4;

/* Decorative comment patterns (C008): separators, banners, dividers without
informational content. These are safe to remove when unequivocally decorative. */
export const DECORATIVE_RE = [
  /^-{3,}\s*$/,
  /^={3,}\s*$/,
  /^\*{3,}\s*$/,
  /^~{3,}\s*$/,
  /^_{3,}\s*$/,
  /^#{3,}\s*$/,
  /^---\s+Phase\s+\d+/,
  /^={3,}\s+.+\s+={3,}\s*$/,
  /^\*+\s+.+\s*\*+\s*$/,
];

/* Build a source-offset index for a file. Handles LF, CRLF and lone CR so that
offsets and line/column numbers stay correct for every supported line ending.
Returns { lineStarts, lineEnds, lines } where line offsets are UTF-16 code
unit offsets into the original source string (the same units the parsers use). */
export function buildLineIndex(source) {
  const lineStarts = [0];
  const lineEnds = [];
  for (let i = 0; i < source.length; i++) {
    const ch = source.charCodeAt(i);
    if (ch === 13) {
      lineEnds.push(i);
      if (source.charCodeAt(i + 1) === 10) i++;
      lineStarts.push(i + 1);
    } else if (ch === 10) {
      lineEnds.push(i);
      lineStarts.push(i + 1);
    }
  }
  lineEnds.push(source.length);
  return { lineStarts, lineEnds, lines: source.split(/\r\n|\r|\n/) };
}

export function lineColFromOffset(index, pos) {
  const { lineStarts } = index;
  let lo = 0;
  let hi = lineStarts.length - 1;
  while (lo <= hi) {
    const mid = (lo + hi) >> 1;
    if (lineStarts[mid] <= pos) lo = mid + 1;
    else hi = mid - 1;
  }
  const lineIdx = Math.max(0, hi);
  return { line: lineIdx + 1, column: pos - lineStarts[lineIdx] };
}

export function languageForFile(filePath) {
  const dot = filePath.lastIndexOf(".");
  if (dot < 0) return null;
  const ext = filePath.slice(dot).toLowerCase();
  for (const [lang, info] of Object.entries(LANGUAGES)) {
    if (info.exts.includes(ext)) return lang;
  }
  return null;
}

export function isExcludedDir(dirName) {
  return EXCLUDED_DIRS.has(dirName);
}

export function isIgnoredFile(filePath) {
  return IGNORED_FILES.has(filePath);
}

export function budgetForLanguage(language) {
  return DEFAULT_BUDGET[language] ?? 3;
}

function words(text) {
  return (text.toLowerCase().match(/[a-z][a-z0-9]*/g) ?? []).filter(
    (w) => w.length > 2 && !STOP_WORDS.has(w) && !CODE_WORDS.has(w),
  );
}

function looseWords(text) {
  const found = new Set();
  for (const match of text.match(/[A-Za-z][a-z0-9]*/g) ?? []) {
    for (const part of match.replace(/([a-z0-9])([A-Z])/g, "$1 $2").split(/[\s_$]+/)) {
      const lower = part.toLowerCase();
      if (lower.length > 2 && !STOP_WORDS.has(lower) && !CODE_WORDS.has(lower)) {
        found.add(lower);
      }
    }
  }
  return found;
}

/* Group consecutive compatible comments into logical comment blocks. A block
keeps every original comment (and therefore its exact source spans); grouping
only adds logical metadata used by budget and split-comment rules. */
export function groupComments(comments) {
  const sorted = [...comments].sort((a, b) => {
    if (a.file !== b.file) return a.file.localeCompare(b.file);
    return a.start - b.start;
  });
  const blocks = [];
  let current = null;

  for (const comment of sorted) {
    const compatible =
      current &&
      current.file === comment.file &&
      current.kind === "line" &&
      comment.kind === "line" &&
      (current.doc === true) === (comment.doc === true) &&
      (current.trailing === true) === (comment.trailing === true) &&
      comment.startLine <= current.endLine + 1;

    if (compatible) {
      current.end = comment.end;
      current.endLine = comment.endLine;
      current.contentLines += comment.contentLines;
      current.comments.push(comment);
    } else {
      current = {
        file: comment.file,
        language: comment.language,
        kind: comment.kind,
        doc: comment.doc === true,
        trailing: comment.trailing === true,
        start: comment.start,
        end: comment.end,
        startLine: comment.startLine,
        endLine: comment.endLine,
        contentLines: comment.contentLines,
        comments: [comment],
      };
      blocks.push(current);
    }
    comment.blockStart = current.start;
    comment.blockEnd = current.end;
    comment.blockStartLine = current.startLine;
    comment.blockEndLine = current.endLine;
    comment.blockContentLines = current.contentLines;
  }

  return blocks;
}

export function contentLines(text) {
  return text
    .split("\n")
    .map((line) => line.replace(/^\s*\*[ \t]?/, ""))
    .filter((line) => line.trim() !== "").length;
}

export function overlapScore(commentText, codeText) {
  const cWords = new Set(words(commentText));
  if (cWords.size === 0) return { score: 0, overlap: 0, matching: [] };
  const codeWords = looseWords(codeText);
  const matching = [...cWords].filter((w) => codeWords.has(w));
  const score = matching.length / cWords.size;
  return { score, overlap: matching.length, matching };
}
