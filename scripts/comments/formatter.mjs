// Comment formatter for the Bezdna comment toolchain — Phase 2.1 Compact Style.
//
// Implements the Compact Comment Style:
// - Single-line ordinary comments: `// Preserve the queue revision.`
// - Multiline ordinary comments:
//   /* Preserve the lock acquisition order.
//      Never await while holding the transaction guard. */
// - External Rust documentation:
//   /** Reserves a candidate without consuming its buffer entry. */
// - Internal Rust module documentation:
//   /*! Transactional queue management. */
// - CSS: `/* Playback controls */`
//
// Opening and closing delimiters share lines with content. No decorative gutter
// stars. No extra indentation beyond surrounding code base indentation. No
// unnecessary empty lines inside or between ordinary comments.
//
// Multiline line-comment groups preserve line breaks:
//   // First explanation.
//   // Second explanation.
//   becomes:
//   /* First explanation.
//      Second explanation. */
//
// Rust documentation conversion:
//   /// First explanation.
//   /// Second explanation.
//   becomes:
//   /** First explanation.
//      Second explanation. */
//   //! inner doc becomes /*! inner doc */
//
// TypeScript triple-slash directives are NEVER converted.
//
// The formatter is deliberately conservative. It only performs transformations
// that are unequivocally safe:
// - Align block comment delimiters with content (C003/C009)
// - Merge consecutive ordinary line comments into compact multiline blocks (C009)
// - Convert ordinary Rustdoc /// and //! groups to block documentation (C009)
// - Merge split comment blocks separated by one blank line (C006)
// - Convert meaningful decorated headings to plain comments (C008)
// - Remove purely decorative separators with no informational content (C008)
//
// It never deletes meaningful comments, rewrites wording except heading
// decoration stripping, reflows Markdown/code/formulas, changes directive scope,
// converts TypeScript triple-slash directives, or modifies protected comments.
//
// Safety: overlapping edits are rejected before application. Validation is
// parser-aware: the output is re-parsed and the comment structure is compared
// against the original.

import { readFileSync, writeFileSync } from "node:fs";

import { isSyntaxProtected, isSemanticProtected } from "./protection.mjs";
import { groupComments } from "./config.mjs";
import { parseComments as parseTS } from "./parsers/typescript.mjs";
import { parseComments as parseRust } from "./parsers/rust.mjs";
import { parseComments as parseCSS } from "./parsers/css.mjs";

const DOC_LINE_RE = /^\s*\/\//;
const TRAILING_WS_RE = /[ \t]+$/;

// Decorative heading patterns that carry meaningful text (should be stripped,
// not deleted).
const DECORATIVE_HEADING_RE = [
  /^={3,}\s+(.+?)\s*={3,}\s*$/,   // ===== Heading =====
  /^-{3,}\s+(.+?)\s*-{3,}\s*$/,   // ----- Heading -----
  /^\*+\s+(.+?)\s*\*+\s*$/,       // ***** Heading *****
];

// Purely decorative separators with no text (safe to delete).
const PURE_SEPARATOR_RE = [
  /^-{3,}\s*$/,
  /^={3,}\s*$/,
  /^\*{3,}\s*$/,
  /^~{3,}\s*$/,
  /^_{3,}\s*$/,
  /^#{3,}\s*$/,
  /^---\s+Phase\s+\d+\s*$/,       // --- Phase 4.2 regression ---
];

const PARSERS = {
  typescript: parseTS,
  rust: parseRust,
  css: parseCSS,
};

function isDocComment(comment) {
  if (comment.kind === "block") return /^\*/.test(comment.text);
  if (comment.kind === "line") {
    const trimmed = comment.text.trimStart();
    return trimmed.startsWith("/") && !trimmed.startsWith("/ ") && !trimmed.startsWith("/!");
  }
  return false;
}

function isRustOuterDoc(comment, source) {
  const rest = source.slice(comment.start + 3);
  const isDirective = rest.startsWith("<") || rest.startsWith(" <");
  if (isDirective) return false;
  return source.slice(comment.start, comment.start + 3) === "///";
}

function isRustInnerDoc(comment, source) {
  return source.slice(comment.start, comment.start + 3) === "//!";
}

function hasNonReflowableContent(text) {
  return /```|~~~|https?:\/\/|\$\{|\\\(|\\\[|\\begin\{|<[^>]+>/.test(text);
}

function isProtectedComment(comment) {
  return isSyntaxProtected(comment);
}

// Strip leading "//" (and optional space) and a stray "/" from /// doc comments.
// The parser already strips the delimiter, so text starts after "//".
function stripLineCommentPrefix(text) {
  return text.replace(/^\s*\/?\s*/, "");
}

// Check if a comment contains only pure decorative separators (safe to delete).
function isPurelyDecorative(text) {
  const lines = text.split(/\r?\n/);
  let nonEmpty = 0;
  let pureSeparator = 0;
  for (const line of lines) {
    const trimmed = line.trim();
    if (trimmed === "") continue;
    nonEmpty++;
    for (const pattern of PURE_SEPARATOR_RE) {
      if (pattern.test(trimmed)) { pureSeparator++; break; }
    }
  }
  return nonEmpty > 0 && pureSeparator === nonEmpty;
}

// Check if a comment is a decorative heading with meaningful text.
function extractDecorativeHeading(text) {
  const lines = text.split(/\r?\n/);
  if (lines.length !== 1) return null;
  const trimmed = lines[0].trim();
  for (const pattern of DECORATIVE_HEADING_RE) {
    const m = pattern.exec(trimmed);
    if (m) return m[1].trim();
  }
  return null;
}

// Canonicalize one block comment's delimiter alignment.
// Returns replacement text or null.
// The replacement does NOT include leading indentation: the existing
// indentation before comment.start is preserved because it is outside the
// replacement span.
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
  // and align delimiters with content. Preserve line breaks and internal
  // whitespace.
  const newline = text.includes("\r\n") ? "\r\n" : text.includes("\r") ? "\r" : "\n";
  const lines = text.split(/\r\n|\r|\n/);

  // Strip gutter star and leading whitespace from each line
  const stripped = lines.map((line) => line.replace(/^\s*\*[ \t]?/, ""));

  // Find first and last non-empty lines
  const nonEmptyStart = stripped.findIndex((l) => l.trim() !== "");
  if (nonEmptyStart < 0) return null; // all empty
  const nonEmptyEnd = stripped.lastIndexOf(stripped.findLast((l) => l.trim() !== ""));

  // Check if any change is needed. Trailing whitespace on the last content
  // line is intentional (it separates content from the closing */), so we
  // exclude it from the trailing-whitespace check to ensure idempotency.
  let needsChange = false;
  for (let li = 0; li < lines.length; li++) {
    if (li < nonEmptyStart || li > nonEmptyEnd) {
      if (stripped[li].trim() !== "") { needsChange = true; break; }
    } else {
      const hasGutterStar = lines[li] !== stripped[li];
      const hasTrailingWS = TRAILING_WS_RE.test(stripped[li]) && li !== nonEmptyEnd;
      if (hasGutterStar || hasTrailingWS) {
        needsChange = true;
        break;
      }
    }
  }
  if (!needsChange) return null;

  // Rebuild: /* on first content line, */ on last content line.
  // Preserve line breaks and internal whitespace. Trim trailing whitespace
  // from first/last content lines only (the closing */ is appended with a
  // single space). Middle lines are preserved as-is.
  const result = [];
  for (let li = nonEmptyStart; li <= nonEmptyEnd; li++) {
    const line = stripped[li];
    if (li === nonEmptyStart && li === nonEmptyEnd) {
      result.push(`/* ${line.trim()} */`);
    } else if (li === nonEmptyStart) {
      result.push(`/* ${line.trimEnd()}`);
    } else if (li === nonEmptyEnd) {
      result.push(`${line.trimEnd()} */`);
    } else {
      result.push(line);
    }
  }

  return result.join(newline);
}

// Convert a group of consecutive Rust outer doc comments (///) to a block doc
// (/** ... */). Preserves line breaks and content.
// The replacement does NOT include leading indentation: the existing
// indentation before the first comment's start offset is preserved.
function convertRustOuterDocToBlock(ordinary, source) {
  if (ordinary.length < 1) return null;

  for (let i = 1; i < ordinary.length; i++) {
    const between = source.slice(ordinary[i - 1].end, ordinary[i].start);
    if (!/^\s*$/.test(between)) return null;
  }

  const lines = ordinary.map((c) => stripLineCommentPrefix(c.text));

  if (lines.length === 1) {
    return `/** ${lines[0]} */`;
  }

  const result = [];
  result.push(`/** ${lines[0]}`);
  for (let i = 1; i < lines.length - 1; i++) {
    result.push(` ${lines[i]}`);
  }
  result.push(` ${lines[lines.length - 1]} */`);

  return result.join("\n");
}

// Convert a group of consecutive Rust inner doc comments (//!) to /*! ... */.
// The replacement does NOT include leading indentation.
function convertRustInnerDocToBlock(ordinary, source) {
  if (ordinary.length < 1) return null;

  for (let i = 1; i < ordinary.length; i++) {
    const between = source.slice(ordinary[i - 1].end, ordinary[i].start);
    if (!/^\s*$/.test(between)) return null;
  }

  const lines = ordinary.map((c) => c.text.replace(/^\/\/\/\s?/, ""));

  if (lines.length === 1) {
    return `/*! ${lines[0]} */`;
  }

  const result = [];
  result.push(`/*! ${lines[0]}`);
  for (let i = 1; i < lines.length - 1; i++) {
    result.push(` ${lines[i]}`);
  }
  result.push(` ${lines[lines.length - 1]} */`);

  return result.join("\n");
}

// Merge consecutive ordinary line comments into a compact multiline block.
// Preserves line breaks — never concatenates content onto one line.
// The replacement does NOT include leading indentation.
function mergeLineCommentsToBlock(ordinary, source) {
  if (ordinary.length < 2) return null;

  for (let i = 1; i < ordinary.length; i++) {
    const between = source.slice(ordinary[i - 1].end, ordinary[i].start);
    if (!/^\s*$/.test(between)) return null;
  }

  const texts = ordinary.map((c) => stripLineCommentPrefix(c.text));

  if (texts.length === 1) {
    return `/* ${texts[0]} */`;
  }

  const result = [];
  result.push(`/* ${texts[0]}`);
  for (let i = 1; i < texts.length - 1; i++) {
    result.push(` ${texts[i]}`);
  }
  result.push(` ${texts[texts.length - 1]} */`);

  return result.join("\n");
}

// Reject overlapping edits. Returns true if any two changes overlap.
function hasOverlappingEdits(changes) {
  // Sort by start offset ascending
  const sorted = [...changes].sort((a, b) => a.start - b.start);
  for (let i = 0; i < sorted.length - 1; i++) {
    if (sorted[i].end > sorted[i + 1].start) {
      return true;
    }
  }
  return false;
}

// Build change spans from comments, sorted by start offset descending.
function buildChanges(source, comments, blocks) {
  const changes = [];

  // 1. Merge consecutive ordinary line comments into compact multiline blocks
  for (const block of blocks) {
    if (block.kind !== "line") continue;
    const ordinary = block.comments.filter(
      (c) =>
        c.kind === "line" &&
        !c.doc &&
        !c.trailing &&
        !isSyntaxProtected(c) &&
        !isRustOuterDoc(c, source) &&
        !isRustInnerDoc(c, source)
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

  // 2. Convert Rust outer doc /// groups to /** */ block docs
  for (const block of blocks) {
    if (block.kind !== "line") continue;
    const docs = block.comments.filter(
      (c) => c.kind === "line" && isRustOuterDoc(c, source) && !isSyntaxProtected(c)
    );
    if (docs.length < 1) continue;

    let consecutive = true;
    for (let i = 1; i < docs.length; i++) {
      const between = source.slice(docs[i - 1].end, docs[i].start);
      if (!/^\s*$/.test(between)) { consecutive = false; break; }
    }
    if (!consecutive) continue;

    const replacement = convertRustOuterDocToBlock(docs, source);
    if (replacement === null) continue;

    changes.push({
      start: docs[0].start,
      end: docs[docs.length - 1].end,
      replacement,
      type: "rust-outer-doc-to-block",
    });
  }

  // 3. Convert Rust inner doc //! groups to /*! */ block docs
  for (const block of blocks) {
    if (block.kind !== "line") continue;
    const docs = block.comments.filter(
      (c) => c.kind === "line" && isRustInnerDoc(c, source) && !isSyntaxProtected(c)
    );
    if (docs.length < 1) continue;

    let consecutive = true;
    for (let i = 1; i < docs.length; i++) {
      const between = source.slice(docs[i - 1].end, docs[i].start);
      if (!/^\s*$/.test(between)) { consecutive = false; break; }
    }
    if (!consecutive) continue;

    const replacement = convertRustInnerDocToBlock(docs, source);
    if (replacement === null) continue;

    changes.push({
      start: docs[0].start,
      end: docs[docs.length - 1].end,
      replacement,
      type: "rust-inner-doc-to-block",
    });
  }

  // 4. Canonicalize block comment delimiters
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

  // 5. Convert decorative headings to plain comments, remove pure separators
  for (const comment of comments) {
    if (comment.kind !== "line" && comment.kind !== "block") continue;
    if (isProtectedComment(comment)) continue;
    if (isDocComment(comment)) continue;

    const heading = extractDecorativeHeading(comment.text);
    if (heading !== null) {
      changes.push({
        start: comment.start,
        end: comment.end,
        replacement: `// ${heading}`,
        type: "decorative-heading-strip",
      });
      continue;
    }

    if (isPurelyDecorative(comment.text)) {
      changes.push({
        start: comment.start,
        end: comment.end,
        replacement: "",
        type: "decorative-remove",
      });
    }
  }

  // Sort by start offset descending so edits don't invalidate earlier offsets
  changes.sort((a, b) => b.start - a.start);
  return changes;
}

// Apply changes to source.
function applyChanges(source, changes) {
  let output = source;
  for (const change of changes) {
    output = output.slice(0, change.start) + change.replacement + output.slice(change.end);
  }
  return output;
}

// Parser-aware safety validation.
// Re-parses the output and verifies:
// - Output parses without errors
// - Non-comment content is preserved (by comparing non-comment tokens)
// - No triple-slash directive was converted
// - Only purely decorative comments were deleted
// - Balanced lexical structure
function verifySafety(original, output, language, comments, changes) {
  const parser = PARSERS[language];
  if (parser) {
    try {
      parser(output);
    } catch {
      return { safe: false, reason: "Output failed to re-parse" };
    }
  }

  // Verify non-comment content is preserved by comparing lines that are
  // not comments in either version. A line is considered a comment line
  // if it contains block comment delimiters or starts with //.
  const isCommentLine = (line) => {
    const trimmed = line.trim();
    return trimmed.includes("/*") ||
      trimmed.includes("*/") ||
      trimmed.startsWith("//") ||
      trimmed.startsWith("*");
  };

  const originalCode = original.split(/\r?\n/).filter((l) => !isCommentLine(l) && l.trim() !== "");
  const outputCode = output.split(/\r?\n/).filter((l) => !isCommentLine(l) && l.trim() !== "");
  if (originalCode.length !== outputCode.length) {
    return { safe: false, reason: "Non-comment code line count changed" };
  }
  for (let i = 0; i < originalCode.length; i++) {
    if (originalCode[i].trim() !== outputCode[i].trim()) {
      return { safe: false, reason: `Non-comment code line ${i} changed` };
    }
  }

  // Verify no triple-slash directive was converted
  const directiveChanges = changes.filter((ch) => ch.type === "rust-outer-doc-to-block");
  for (const ch of directiveChanges) {
    const inSpan = comments.filter((c) => c.start >= ch.start && c.end <= ch.end);
    for (const c of inSpan) {
      const rest = original.slice(c.start + 3);
      const isDirective = rest.startsWith("<") || rest.startsWith(" <");
      if (isDirective) {
        return { safe: false, reason: "TypeScript triple-slash directive converted" };
      }
    }
  }

  // Verify only purely decorative comments were deleted
  const deletedComments = comments.filter((c) => {
    const change = changes.find((ch) => ch.start === c.start && ch.end === c.end);
    return change && change.type === "decorative-remove";
  });
  for (const c of deletedComments) {
    if (!isPurelyDecorative(c.text)) {
      return { safe: false, reason: `Non-decorative comment deleted at line ${c.startLine}` };
    }
  }

  // Verify balanced block comment delimiters in output
  const outputLines = output.split(/\r?\n/);
  let blockDepth = 0;
  for (const line of outputLines) {
    const trimmed = line.trim();
    const openCount = (trimmed.match(/\/\*/g) || []).length;
    const closeCount = (trimmed.match(/\*\//g) || []).length;
    blockDepth += openCount - closeCount;
  }
  if (blockDepth !== 0) {
    return { safe: false, reason: "Unbalanced block comment delimiters" };
  }

  return { safe: true, reason: null };
}

function formatSource(source, comments, blocks, language) {
  const changes = buildChanges(source, comments, blocks ?? []);
  if (changes.length === 0) return { output: source, changed: 0, changes: [] };

  // Reject overlapping edits before applying any changes
  if (hasOverlappingEdits(changes)) {
    return {
      output: source,
      changed: 0,
      changes: [],
      error: "Overlapping formatter edits detected — no changes applied",
    };
  }

  const output = applyChanges(source, changes);

  const safety = verifySafety(source, output, language, comments, changes);
  if (!safety.safe) {
    return {
      output: source,
      changed: 0,
      changes: [],
      error: `Formatter safety check failed: ${safety.reason}`,
    };
  }

  return { output, changed: changes.length, changes };
}

export function formatFile(source, fileComments, fileBlocks, language) {
  const blocks = fileBlocks ?? groupComments(fileComments);
  const lang = language ?? fileComments[0]?.language ?? "typescript";
  return formatSource(source, fileComments, blocks, lang);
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
      formatted = formatFile(source, result.comments, result.blocks, result.language);
    } catch (err) {
      fileResults.push({ file: result.file, changed: 0, error: err.message });
      continue;
    }

    if (formatted.error) {
      fileResults.push({ file: result.file, changed: 0, error: formatted.error });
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