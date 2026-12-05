// Comment formatter for the Bezdna comment toolchain.
//
// The formatter is deliberately conservative. It only performs transformations
// that cannot change comment meaning or attachment:
// - collapse redundant whitespace in ordinary single-line block comments;
// - align an existing star gutter by removing extra spaces after "*";
// - trim trailing whitespace inside block comments.
//
// It never deletes comments, rewrites wording, moves trailing comments, merges
// groups, converts documentation, reflows Markdown/code/formulas, changes
// directive scope, or modifies protected comments.

import { readFileSync, writeFileSync } from "node:fs";

import { isSyntaxProtected } from "./protection.mjs";

const DOC_LINE_RE = /^\s*[/!]/;

function isDocComment(comment) {
  if (comment.kind === "block") return /^\*/.test(comment.text);
  if (comment.kind === "line") return DOC_LINE_RE.test(comment.text);
  return false;
}

function hasNonReflowableContent(text) {
  return /```|~~~|https?:\/\/|\$\{|\\\(|\\\[|\\begin\{|<[^>]+>/.test(text);
}

function isProtectedComment(comment) {
  return isSyntaxProtected(comment);
}

// Canonicalize one block comment. Returns the replacement text or null when
// the comment must be left untouched.
function canonicalizeBlock(comment) {
  if (isProtectedComment(comment) || isDocComment(comment)) return null;
  if (comment.trailing) return null;
  if (hasNonReflowableContent(comment.text)) return null;

  const text = comment.text;

  // Single-line block comment: normalize only the outer padding. Internal
  // whitespace is preserved verbatim because collapsing it may change meaning.
  if (!/[\r\n]/.test(text)) {
    const inner = text.trim();
    if (inner === "") return null;
    return `/* ${inner} */`;
  }

  // Multi-line comment: preserve every line, its indentation and all internal
  // whitespace. Only trailing whitespace is removed.
  const newline = text.includes("\r\n") ? "\r\n" : text.includes("\r") ? "\r" : "\n";
  const lines = text.split(/\r\n|\r|\n/);
  let touched = false;
  const normalized = lines.map((line) => {
    const next = line.replace(/[ \t]+$/, "");
    if (next !== line) touched = true;
    return next;
  });
  if (!touched) return null;

  // Never reflow a multi-line comment into one line or vice versa.
  return `/*${normalized.join(newline)}*/`;
}

// Verify that everything outside comment spans is byte-for-byte identical.
function reconstruct(original, comments, changes) {
  const byStart = new Map(changes.map((c) => [c.start, c]));
  const sorted = [...comments].sort((a, b) => a.start - b.start);
  let cursor = 0;
  let expected = "";
  for (const comment of sorted) {
    expected += original.slice(cursor, comment.start);
    const change = byStart.get(comment.start);
    expected += change ? change.replacement : original.slice(comment.start, comment.end);
    cursor = comment.end;
  }
  return expected + original.slice(cursor);
}

function formatSource(source, comments) {
  const sorted = [...comments].sort((a, b) => b.start - a.start);
  let output = source;
  let changed = 0;
  const changes = [];

  for (const comment of sorted) {
    if (comment.kind !== "block") continue;
    const replacement = canonicalizeBlock(comment);
    if (replacement === null) continue;
    if (replacement === source.slice(comment.start, comment.end)) continue;

    output = output.slice(0, comment.start) + replacement + output.slice(comment.end);
    changes.push({ start: comment.start, end: comment.end, replacement });
    changed++;
  }

  if (changed > 0 && reconstruct(source, comments, changes) !== output) {
    throw new Error("Formatter safety check failed: non-comment content changed");
  }

  return { output, changed, changes };
}

export function formatFile(source, fileComments) {
  return formatSource(source, fileComments);
}

export function formatResults(results, write = false) {
  let totalChanged = 0;
  const fileResults = [];

  for (const result of results) {
    if (result.parserError || result.validationError || result.comments.length === 0) {
      fileResults.push({ file: result.file, changed: 0, error: result.error });
      continue;
    }

    const source = readFileSync(result.file, "utf8");
    let formatted;
    try {
      formatted = formatFile(source, result.comments);
    } catch (err) {
      fileResults.push({ file: result.file, changed: 0, error: err.message });
      continue;
    }

    totalChanged += formatted.changed;
    fileResults.push({
      file: result.file,
      changed: formatted.changed,
      changes: formatted.changes,
    });

    if (write && formatted.changed > 0) {
      writeFileSync(result.file, formatted.output, "utf8");
    }
  }

  return { totalChanged, fileResults };
}
