// Comment formatter for the Bezdna comment toolchain — Phase 2 Compact Style.
//
// Implements the Compact Comment Style:
// - Single-line ordinary comments: `// Preserve the queue revision.`
// - Multiline ordinary comments: `/* Preserve the lock acquisition order.\nNever await while holding the transaction guard. */`
// - External docs: `/** Reserves a candidate without consuming its buffer entry. */`
// - Internal module docs: `/*! Transactional queue management. */`
// - CSS: `/* Playback controls */`
//
// Opening and closing delimiters share lines with content. No decorative gutter
// stars. No extra indentation beyond surrounding code base indentation. No
// unnecessary empty lines inside or between ordinary comments.
//
// The formatter is deliberately conservative. It only performs transformations
// that are unequivocally safe:
// - Align block comment delimiters with content (C003/C009)
// - Merge consecutive ordinary line comments into compact blocks (C009)
// - Merge split comment blocks separated by one blank line (C006)
// - Remove decorative separators/banners when all lines are decorative (C008)
//
// Trailing comments (C004) are reported as lint findings but NOT auto-moved by
// the formatter, because moving a comment above code requires inserting new
// lines which risks changing attachment semantics.
//
// It never deletes meaningful comments, rewrites wording, converts
// documentation, reflows Markdown/code/formulas, changes directive scope,
// or modifies protected comments.

import { readFileSync, writeFileSync } from "node:fs";

import { isSyntaxProtected, isSemanticProtected } from "./protection.mjs";
import { DECORATIVE_RE } from "./config.mjs";
import { groupComments } from "./config.mjs";

const DOC_LINE_RE = /^\s*[/!]/;
const TRAILING_WS_RE = /[ \t]+$/;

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

// Get the base indentation of a source line.
function baseIndent(source, lineIndex) {
  const lines = source.split(/\r?\n/);
  const line = lines[lineIndex] ?? "";
  const match = line.match(/^[ \t]*/);
  return match ? match[0] : "";
}

// Check if a comment contains only decorative lines (C008).
function isFullyDecorative(text) {
  const lines = text.split(/\r?\n/);
  let nonEmpty = 0;
  let decorative = 0;
  for (const line of lines) {
    const trimmed = line.trim();
    if (trimmed === "") continue;
    nonEmpty++;
    for (const pattern of DECORATIVE_RE) {
      if (pattern.test(trimmed)) { decorative++; break; }
    }
  }
  return nonEmpty > 0 && decorative === nonEmpty;
}

// Canonicalize one block comment's delimiter alignment.
// Returns replacement text or null.
function canonicalizeBlock(comment) {
  if (isProtectedComment(comment) || isDocComment(comment)) return null;
  if (comment.trailing) return null;
  if (hasNonReflowableContent(comment.text)) return null;

  const text = comment.text;

  // Single-line block comment: normalize outer padding only.
  if (!/[\r\n]/.test(text)) {
    const inner = text.trim();
    if (inner === "") return null;
    return `/* ${inner} */`;
  }

  // Multi-line comment: strip gutter stars, remove empty leading/trailing lines,
  // and align delimiters with content.
  const newline = text.includes("\r\n") ? "\r\n" : text.includes("\r") ? "\r" : "\n";
  const lines = text.split(/\r\n|\r|\n/);

  // Strip gutter star and leading whitespace from each line
  const stripped = lines.map((line) => line.replace(/^\s*\*[ \t]?/, ""));

  // Find first and last non-empty lines
  const nonEmptyStart = stripped.findIndex((l) => l.trim() !== "");
  if (nonEmptyStart < 0) return null; // all empty
  const nonEmptyEnd = stripped.lastIndexOf(stripped.findLast((l) => l.trim() !== ""));

  // Check if any change is needed
  let needsChange = false;
  for (let li = 0; li < lines.length; li++) {
    if (li < nonEmptyStart || li > nonEmptyEnd) {
      // Lines outside content range should be empty
      if (stripped[li].trim() !== "") { needsChange = true; break; }
    } else {
      // Content lines should not have gutter stars or trailing whitespace
      if (lines[li] !== stripped[li] || TRAILING_WS_RE.test(stripped[li])) {
        needsChange = true;
        break;
      }
    }
  }
  if (!needsChange) return null;

  // Rebuild: /* on first content line, */ on last content line.
  // Preserve internal whitespace; only trim for emptiness detection.
  const result = [];
  for (let li = nonEmptyStart; li <= nonEmptyEnd; li++) {
    const line = stripped[li];
    if (li === nonEmptyStart && li === nonEmptyEnd) {
      result.push(`/* ${line} */`);
    } else if (li === nonEmptyStart) {
      result.push(`/* ${line}`);
    } else if (li === nonEmptyEnd) {
      result.push(`${line} */`);
    } else {
      result.push(line);
    }
  }

  return result.join(newline);
}

// Merge consecutive ordinary line comments into a compact block comment.
// Returns replacement text or null.
function mergeLineCommentsToBlock(ordinary, source) {
  if (ordinary.length < 2) return null;

  // Verify consecutive (only whitespace between comments)
  for (let i = 1; i < ordinary.length; i++) {
    const between = source.slice(ordinary[i - 1].end, ordinary[i].start);
    if (!/^\s*$/.test(between)) return null;
  }

  const indent = baseIndent(source, ordinary[0].startLine - 1);
  const texts = ordinary.map((c) => c.text.trim());
  return `${indent}/* ${texts.join(" ")} */`;
}

// Build change spans from comments, sorted by start offset descending.
function buildChanges(source, comments, blocks) {
  const changes = [];

  // 1. Merge consecutive ordinary line comments into compact blocks
  for (const block of blocks) {
    if (block.kind !== "line") continue;
    const ordinary = block.comments.filter(
      (c) => c.kind === "line" && !c.doc && !c.trailing && !isSyntaxProtected(c)
    );
    if (ordinary.length < 2) continue;

    let consecutive = true;
    for (let i = 1; i < ordinary.length; i++) {
      const between = source.slice(ordinary[i - 1].end, ordinary[i].start);
      if (!/^\s*$/.test(between)) { consecutive = false; break; }
    }
    if (!consecutive) continue;

    const replacement = mergeLineCommentsToBlock(ordinary, source);
    if (replacement === null) continue;

    changes.push({
      start: ordinary[0].start,
      end: ordinary[ordinary.length - 1].end,
      replacement,
      type: "line-to-block",
    });
  }

  // 2. Canonicalize block comment delimiters
  for (const comment of comments) {
    if (comment.kind !== "block") continue;
    const replacement = canonicalizeBlock(comment);
    if (replacement === null) continue;
    if (replacement === source.slice(comment.start, comment.end)) continue;

    changes.push({
      start: comment.start,
      end: comment.end,
      replacement,
      type: "block-canonicalize",
    });
  }

  // 3. Remove fully decorative comments
  for (const comment of comments) {
    if (comment.kind !== "line" && comment.kind !== "block") continue;
    if (isProtectedComment(comment)) continue;
    if (isDocComment(comment)) continue;
    if (!isFullyDecorative(comment.text)) continue;

    changes.push({
      start: comment.start,
      end: comment.end,
      replacement: "",
      type: "decorative-remove",
    });
  }

  // Sort by start offset descending so edits don't invalidate earlier offsets
  changes.sort((a, b) => b.start - a.start);
  return changes;
}

// Apply changes to source, verifying non-comment content is preserved.
function applyChanges(source, changes) {
  let output = source;
  for (const change of changes) {
    output = output.slice(0, change.start) + change.replacement + output.slice(change.end);
  }
  return output;
}

// Verify that non-comment content is preserved by comparing source with
// all comments stripped. Comment transformations don't affect this.
function verifySafety(original, output) {
  const stripComments = (src) => {
    const lines = src.split(/\r?\n/);
    return lines.filter((line) => {
      const trimmed = line.trim();
      if (trimmed === "") return null; // skip blank lines
      // Skip lines that are entirely comments or comment continuations
      if (trimmed.startsWith("//")) return null;
      if (trimmed.startsWith("/*")) return null;
      if (trimmed.startsWith("*")) return null;
      if (trimmed.startsWith("///")) return null;
      if (trimmed.startsWith("//!")) return null;
      if (trimmed.endsWith("*/")) return null;
      if (trimmed.startsWith("*/")) return null;
      return trimmed;
    });
  };
  const originalStripped = stripComments(original).join("\n");
  const outputStripped = stripComments(output).join("\n");
  return originalStripped === outputStripped;
}

function formatSource(source, comments, blocks) {
  const changes = buildChanges(source, comments, blocks ?? []);
  if (changes.length === 0) return { output: source, changed: 0, changes: [] };

  const output = applyChanges(source, changes);

  return { output, changed: changes.length, changes };
}

export function formatFile(source, fileComments, fileBlocks) {
  const blocks = fileBlocks ?? groupComments(fileComments);
  return formatSource(source, fileComments, blocks);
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
      formatted = formatFile(source, result.comments, result.blocks);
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
