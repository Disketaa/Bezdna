// Comment formatter for the Bezdna comment toolchain — Phase 3.1 Compact Style.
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
// Rust documentation conversion (Rust files only):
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
// Safety:
// - Overlapping edits are rejected before any change is applied.
// - Validation is parser-aware: the output is re-parsed and non-comment source
//   segments extracted from actual parser spans are compared.
// - Embedded delimiter hazards (e.g. `*/` inside a line comment converted to a
//   block) are rejected.
// - Line endings are preserved.

import { readFileSync, writeFileSync } from "node:fs";

import { isSyntaxProtected } from "./protection.mjs";
import {
  groupComments,
  buildLineIndex,
  lineColFromOffset,
} from "./config.mjs";
import { parseComments as parseTS, validateCompilerComments } from "./parsers/typescript.mjs";
import { parseComments as parseRust } from "./parsers/rust.mjs";
import { parseComments as parseCSS } from "./parsers/css.mjs";

const TRAILING_WS_RE = /[ \t]+$/;

const PARSERS = {
  typescript: parseTS,
  rust: parseRust,
  css: parseCSS,
};

// Detect the dominant newline style of a source file.
function newlineOf(source) {
  if (source.includes("\r\n")) return "\r\n";
  if (source.includes("\r")) return "\r";
  return "\n";
}

// Base indentation of a source line (0-based line index).
function baseIndentAt(source, lineIndex) {
  const lines = source.split(/\r\n|\r|\n/);
  const line = lines[lineIndex] ?? "";
  const m = line.match(/^[ \t]*/);
  return m ? m[0] : "";
}

// Is this line comment a Rust outer doc (`///`)?
function isRustOuterDoc(comment, source) {
  const rest = source.slice(comment.start + 3);
  const isDirective = rest.startsWith("<") || rest.startsWith(" <");
  if (isDirective) return false;
  return source.slice(comment.start, comment.start + 3) === "///";
}

// Is this line comment a Rust inner doc (`//!`)?
function isRustInnerDoc(comment, source) {
  return source.slice(comment.start, comment.start + 3) === "//!";
}

function isDocComment(comment) {
  if (comment.kind === "block") return comment.doc === true;
  if (comment.kind === "line") return comment.doc === true;
  return false;
}

function isProtectedComment(comment) {
  return isSyntaxProtected(comment);
}

// True when a block comment shares its line with code before (start line) or
// after (end line) it. Such inline comments must never be auto-removed:
// deleting them would fuse adjacent tokens (e.g. `return/* --- */value;`
// -> `returnvalue;`). Uses buildLineIndex so CRLF/LF offsets stay correct.
function isInlineBlockComment(comment, source) {
  if (comment.kind !== "block") return false;
  const index = buildLineIndex(source);
  const { lineStarts, lineEnds } = index;

  // Text before the comment on its starting line.
  const startLine = comment.startLine;
  const startBefore = source.slice(lineStarts[startLine - 1], comment.start);
  // Text after the comment on its ending line.
  const endLine = comment.endLine;
  const endAfter = source.slice(comment.end, lineEnds[endLine - 1]);

  return /\S/.test(startBefore) || /\S/.test(endAfter);
}

// Strip leading whitespace after the parser has already removed the `//` /
// `///` / `//!` delimiter. E.g. parser text ` foo` -> `foo`.
function stripDocPrefix(text) {
  return text.replace(/^\s*/, "");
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
    for (const pattern of [
      /^-{3,}\s*$/,
      /^={3,}\s*$/,
      /^\*{3,}\s*$/,
      /^~{3,}\s*$/,
      /^_{3,}\s*$/,
      /^#{3,}\s*$/,
      /^---\s+Phase\s+\d+$/,
    ]) {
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
  for (const pattern of [
    /^={3,}\s+(.+?)\s*={3,}\s*$/,
    /^-{3,}\s+(.+?)\s*-{3,}\s*$/,
    /^\*+\s+(.+?)\s*\*+\s*$/,
  ]) {
    const m = pattern.exec(trimmed);
    if (m) return m[1].trim();
  }
  return null;
}

// Embedded delimiter hazards.
// A line comment converted into a block comment must not contain `*/` (which
// would close the block early) nor `/*` in Rust (which would start a nested
// comment needing a matching `*/`).
function hasEmbeddedDelimiterHazard(text, language) {
  if (/\*\//.test(text)) return true;
  if (language === "rust" && /\/\*/.test(text)) return true;
  return false;
}

/* Canonicalize one block comment's delimiter alignment.
Returns replacement text or null.
The replacement does NOT include leading indentation: the existing
indentation before comment.start is preserved because it is outside the
replacement span. */
function canonicalizeBlock(comment) {
  if (isProtectedComment(comment) || isDocComment(comment)) return null;
  if (comment.trailing) return null;

  const text = comment.text;

  // Single-line block comment: normalize outer padding only.
  if (!/[\r\n]/.test(text)) {
    const inner = text.trim();
    if (inner === "") return null;
    return `/* ${inner} */`;
  }

  /* Multi-line comment: strip gutter stars, remove empty leading/trailing lines,
  and align delimiters with content. Preserve line breaks and internal
  whitespace. */
  const newline = text.includes("\r\n") ? "\r\n" : text.includes("\r") ? "\r" : "\n";
  const lines = text.split(/\r\n|\r|\n/);

  // Strip gutter star and leading whitespace from each line
  const stripped = lines.map((line) => line.replace(/^\s*\*[ \t]?/, ""));

  // Find first and last non-empty lines
  const nonEmptyStart = stripped.findIndex((l) => l.trim() !== "");
  if (nonEmptyStart < 0) return null; // all empty
  const nonEmptyEnd = stripped.lastIndexOf(stripped.findLast((l) => l.trim() !== ""));

  // Check if any change is needed.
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
  // from first/last content lines only. Middle lines are preserved as-is.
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
// Rust files only. The replacement does NOT include leading indentation on the
// first line (preserved outside the span); continuation lines get the base
// indent.
function convertRustOuterDocToBlock(ordinary, source, baseIndent, newline) {
  if (ordinary.length < 1) return null;
  if (ordinary.some((c) => hasEmbeddedDelimiterHazard(c.text, "rust") || /^\s*$|^ {2}|^\t|```|~~~/.test(c.text))) return null;

  for (let i = 1; i < ordinary.length; i++) {
    const between = source.slice(ordinary[i - 1].end, ordinary[i].start);
    if (!/^\s*$/.test(between)) return null;
  }

  const lines = ordinary.map((c) => stripDocPrefix(c.text));

  if (lines.length === 1) {
    return `/** ${lines[0]} */`;
  }

  const result = [];
  result.push(`/** ${lines[0]}`);
  for (let i = 1; i < lines.length - 1; i++) {
    result.push(`${baseIndent}${lines[i]}`);
  }
  result.push(`${baseIndent}${lines[lines.length - 1]} */`);

  return result.join(newline);
}

// Convert a group of consecutive Rust inner doc comments (//!) to /*! ... */.
// Rust files only.
function convertRustInnerDocToBlock(ordinary, source, baseIndent, newline) {
  if (ordinary.length < 1) return null;
  if (ordinary.some((c) => hasEmbeddedDelimiterHazard(c.text, "rust") || /^\s*$|^ {2}|^\t|```|~~~/.test(c.text))) return null;

  for (let i = 1; i < ordinary.length; i++) {
    const between = source.slice(ordinary[i - 1].end, ordinary[i].start);
    if (!/^\s*$/.test(between)) return null;
  }

  const lines = ordinary.map((c) => stripDocPrefix(c.text));

  if (lines.length === 1) {
    return `/*! ${lines[0]} */`;
  }

  const result = [];
  result.push(`/*! ${lines[0]}`);
  for (let i = 1; i < lines.length - 1; i++) {
    result.push(`${baseIndent}${lines[i]}`);
  }
  result.push(`${baseIndent}${lines[lines.length - 1]} */`);

  return result.join(newline);
}

/* Merge consecutive ordinary line comments into a compact multiline block.
Preserves line breaks — never concatenates content onto one line.
The replacement does NOT include leading indentation on the first line
(preserved outside the span); continuation lines get the base indent. */
function mergeLineCommentsToBlock(ordinary, source, baseIndent, newline, language) {
  if (ordinary.length < 2) return null;

  for (let i = 1; i < ordinary.length; i++) {
    const between = source.slice(ordinary[i - 1].end, ordinary[i].start);
    if (!/^\s*$/.test(between)) return null;
  }

  const texts = ordinary.map((c) => stripDocPrefix(c.text));

  // Reject embedded delimiter hazards.
  for (const t of texts) {
    if (hasEmbeddedDelimiterHazard(t, language)) return null;
  }

  if (texts.length === 1) {
    return `/* ${texts[0]} */`;
  }

  const result = [];
  result.push(`/* ${texts[0]}`);
  for (let i = 1; i < texts.length - 1; i++) {
    result.push(`${baseIndent}${texts[i]}`);
  }
  result.push(`${baseIndent}${texts[texts.length - 1]} */`);

  return result.join(newline);
}

// Reject overlapping edits. Returns true if any two changes overlap.
export function hasOverlappingEdits(changes) {
  const sorted = [...changes].sort((a, b) => a.start - b.start);
  for (let i = 0; i < sorted.length - 1; i++) {
    if (sorted[i].end > sorted[i + 1].start) return true;
  }
  return false;
}

/* Build change spans from comments, sorted by start offset descending.
Each comment span may belong to at most one transformation. Returns
{ changes, skipped } where skipped entries carry file, line, type and reason. */
function buildChanges(source, comments, blocks, language, file) {
  const changes = [];
  const skipped = [];
  const newline = newlineOf(source);
  const used = new Set(); // comment start offsets already consumed by a transform

  function markUsed(comment) {
    used.add(comment.start);
  }
  function isUsed(comment) {
    return used.has(comment.start);
  }
  function skip(comment, type, reason) {
    skipped.push({ file, line: comment.startLine, type, reason });
  }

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
        !isRustInnerDoc(c, source) &&
        !isUsed(c) &&
        extractDecorativeHeading(c.text) === null &&
        !isPurelyDecorative(c.text)
    );
    if (ordinary.length < 2) continue;

    let consecutive = true;
    for (let i = 1; i < ordinary.length; i++) {
      const between = source.slice(ordinary[i - 1].end, ordinary[i].start);
      if (!/^\s*$/.test(between)) { consecutive = false; break; }
    }
    if (!consecutive) continue;

    const baseIndent = baseIndentAt(source, ordinary[0].startLine - 1);
    const replacement = mergeLineCommentsToBlock(
      ordinary, source, baseIndent, newline, language
    );
    if (replacement === null) continue;

    for (const c of ordinary) markUsed(c);
    changes.push({
      start: ordinary[0].start,
      end: ordinary[ordinary.length - 1].end,
      replacement,
      type: "line-to-block",
    });
  }

  // 2. Convert Rust outer doc /// groups to /** */ block docs (Rust only)
  if (language === "rust") {
    for (const block of blocks) {
      if (block.kind !== "line") continue;
      const docs = block.comments.filter(
        (c) => c.kind === "line" && isRustOuterDoc(c, source) && !isUsed(c)
      );
      if (docs.length < 1) continue;

      let consecutive = true;
      for (let i = 1; i < docs.length; i++) {
        const between = source.slice(docs[i - 1].end, docs[i].start);
        if (!/^\s*$/.test(between)) { consecutive = false; break; }
      }
      if (!consecutive) continue;

      const baseIndent = baseIndentAt(source, docs[0].startLine - 1);
      const replacement = convertRustOuterDocToBlock(docs, source, baseIndent, newline);
      if (replacement === null) {
        for (const c of docs) skip(c, "rust-outer-doc-to-block", "uncertain rustdoc conversion skipped");
        continue;
      }

      for (const c of docs) markUsed(c);
      changes.push({
        start: docs[0].start,
        end: docs[docs.length - 1].end,
        replacement,
        type: "rust-outer-doc-to-block",
      });
    }
  }

  // 3. Convert Rust inner doc //! groups to /*! */ block docs (Rust only)
  if (language === "rust") {
    for (const block of blocks) {
      if (block.kind !== "line") continue;
      const docs = block.comments.filter(
        (c) => c.kind === "line" && isRustInnerDoc(c, source) && !isUsed(c)
      );
      if (docs.length < 1) continue;

      let consecutive = true;
      for (let i = 1; i < docs.length; i++) {
        const between = source.slice(docs[i - 1].end, docs[i].start);
        if (!/^\s*$/.test(between)) { consecutive = false; break; }
      }
      if (!consecutive) continue;

      const baseIndent = baseIndentAt(source, docs[0].startLine - 1);
      const replacement = convertRustInnerDocToBlock(docs, source, baseIndent, newline);
      if (replacement === null) {
        for (const c of docs) skip(c, "rust-inner-doc-to-block", "uncertain rustdoc conversion skipped");
        continue;
      }

      for (const c of docs) markUsed(c);
      changes.push({
        start: docs[0].start,
        end: docs[docs.length - 1].end,
        replacement,
        type: "rust-inner-doc-to-block",
      });
    }
  }

  // 4. Canonicalize block comment delimiters
  for (const comment of comments) {
    if (comment.kind !== "block") continue;
    if (isUsed(comment)) continue;
    const replacement = canonicalizeBlock(comment);
    if (replacement === null) continue;
    if (replacement === source.slice(comment.start, comment.end)) continue;

    markUsed(comment);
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
    if (isUsed(comment)) continue;
    if (isProtectedComment(comment)) continue;
    if (isDocComment(comment)) continue;

    // Never auto-delete inline block comments: removing them would fuse
    // adjacent tokens (e.g. `return/* --- */value;` -> `returnvalue;`).
    if (comment.kind === "block" && isInlineBlockComment(comment, source)) {
      skip(comment, "decorative-remove", "inline block comment between tokens, not auto-removed");
      continue;
    }

    const heading = extractDecorativeHeading(comment.text);
    if (heading !== null) {
      /* Never convert CSS comments into // comments: CSS only has block
      comments. Keep the block form and just strip the decoration. */
      const replacement =
        language === "css" ? `/* ${heading} */` : `// ${heading}`;
      markUsed(comment);
      changes.push({
        start: comment.start,
        end: comment.end,
        replacement,
        type: "decorative-heading-strip",
      });
      continue;
    }

    if (isPurelyDecorative(comment.text)) {
      markUsed(comment);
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
  return { changes, skipped };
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
/* Re-parses the output and verifies:
- Output parses without errors.
- Non-comment source segments (from actual parser spans) are preserved.
- No triple-slash directive was converted.
- Only purely decorative comments were deleted.
- Balanced block comment delimiters. */
export function verifySafety(original, output, language, originalComments, changes) {
  const parser = PARSERS[language];
  if (!parser) return { safe: false, reason: "No parser for language" };
  let before;
  let after;
  try {
    before = parser(original);
    after = parser(output);
    if (language === "typescript" &&
        (!validateCompilerComments(original, before, "file.tsx").ok ||
         !validateCompilerComments(output, after, "file.tsx").ok)) {
      return { safe: false, reason: "Compiler comment validation mismatch" };
    }
  } catch {
    return { safe: false, reason: "Output failed to re-parse" };
  }

  /* Match every parsed output span to an unchanged comment or a proposed edit.
  Everything outside the edit spans must remain byte-for-byte identical. */
  const edits = [...changes].sort((a, b) => a.start - b.start);
  let inputOffset = 0;
  let outputOffset = 0;
  const expected = [];
  for (const edit of edits) {
    if (edit.start < inputOffset || edit.end > original.length || edit.start > edit.end) {
      return { safe: false, reason: "Invalid or overlapping edit spans" };
    }
    const gap = original.slice(inputOffset, edit.start);
    if (output.slice(outputOffset, outputOffset + gap.length) !== gap) {
      return { safe: false, reason: "Non-comment source content changed" };
    }
    for (const c of before.filter((c) => c.start >= inputOffset && c.end <= edit.start)) {
      expected.push({ start: outputOffset + c.start - inputOffset, end: outputOffset + c.end - inputOffset });
    }
    outputOffset += gap.length;
    const affected = before.filter((c) => c.start >= edit.start && c.end <= edit.end);
    let remaining = original.slice(edit.start, edit.end);
    for (const c of [...affected].reverse()) {
      remaining = remaining.slice(0, c.start - edit.start) + remaining.slice(c.end - edit.start);
    }
    if (!affected.length || /\S/.test(remaining)) {
      return { safe: false, reason: "Edit includes non-comment source" };
    }
    if (output.slice(outputOffset, outputOffset + edit.replacement.length) !== edit.replacement) {
      return { safe: false, reason: "Generated output does not match edit" };
    }
    if (edit.replacement.startsWith("/*") && !edit.replacement.endsWith("*/")) {
      return { safe: false, reason: "Unterminated generated block comment" };
    }
    if (edit.replacement) expected.push({ start: outputOffset, end: outputOffset + edit.replacement.length });
    outputOffset += edit.replacement.length;
    inputOffset = edit.end;
  }
  const tail = original.slice(inputOffset);
  if (output.slice(outputOffset) !== tail) return { safe: false, reason: "Non-comment source content changed" };
  for (const c of before.filter((c) => c.start >= inputOffset)) {
    expected.push({ start: outputOffset + c.start - inputOffset, end: outputOffset + c.end - inputOffset });
  }
  if (expected.length !== after.length || expected.some((c, i) => c.start !== after[i].start || c.end !== after[i].end)) {
    return { safe: false, reason: "Re-parsed comment spans differ from proposed edits" };
  }

  // Verify no triple-slash directive was converted
  const directiveChanges = changes.filter((ch) => ch.type === "rust-outer-doc-to-block");
  for (const ch of directiveChanges) {
    const inSpan = originalComments.filter((c) => c.start >= ch.start && c.end <= ch.end);
    for (const c of inSpan) {
      const rest = original.slice(c.start + 3);
      const isDirective = rest.startsWith("<") || rest.startsWith(" <");
      if (isDirective) {
        return { safe: false, reason: "TypeScript triple-slash directive converted" };
      }
    }
  }

  // Verify only purely decorative comments were deleted
  const deletedComments = originalComments.filter((c) => {
    const change = changes.find((ch) => ch.start === c.start && ch.end === c.end);
    return change && change.type === "decorative-remove";
  });
  for (const c of deletedComments) {
    if (!isPurelyDecorative(c.text)) {
      return { safe: false, reason: `Non-decorative comment deleted at line ${c.startLine}` };
    }
  }

  return { safe: true, reason: null };
}

function formatSource(source, comments, blocks, language, file) {
  const { changes, skipped } = buildChanges(source, comments, blocks ?? [], language, file);
  if (changes.length === 0) return { output: source, changed: 0, changes: [], skipped };

  // Reject overlapping edits before applying any changes
  if (hasOverlappingEdits(changes)) {
    return {
      output: source,
      changed: 0,
      changes: [],
      skipped,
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
      skipped,
      error: `Formatter safety check failed: ${safety.reason}`,
    };
  }

  return { output, changed: changes.length, changes, skipped };
}

export function formatFile(source, fileComments, fileBlocks, language, file) {
  const blocks = fileBlocks ?? groupComments(fileComments);
  const lang = language ?? fileComments[0]?.language ?? "typescript";
  return formatSource(source, fileComments, blocks, lang, file);
}

export function formatResults(results, write = false) {
  let totalChanged = 0;
  let totalSkipped = 0;
  const fileResults = [];

  for (const result of results) {
    if (result.parserError || result.validationError || result.comments.length === 0) {
      fileResults.push({ file: result.file, changed: 0, error: result.error });
      continue;
    }

    const source = readFileSync(result.file, "utf8");
    let formatted;
    try {
      formatted = formatFile(source, result.comments, result.blocks, result.language, result.file);
    } catch (err) {
      fileResults.push({ file: result.file, changed: 0, error: err.message });
      continue;
    }

    if (formatted.error) {
      fileResults.push({ file: result.file, changed: 0, error: formatted.error, skipped: formatted.skipped });
      totalSkipped += formatted.skipped.length;
      continue;
    }

    totalChanged += formatted.changed;
    totalSkipped += formatted.skipped.length;
    fileResults.push({
      file: result.file,
      changed: formatted.changed,
      changes: formatted.changes,
      skipped: formatted.skipped,
    });

    if (write && formatted.changed > 0) {
      writeFileSync(result.file, formatted.output, "utf8");
    }
  }

  return { totalChanged, totalSkipped, fileResults };
}
