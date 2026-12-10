/* Formats comments according to Bezdna's comment policy.
Rejects edits that change source spans outside the comments. */

import { readFileSync, writeFileSync } from "node:fs";

import { isSyntaxProtected } from "./protection.mjs";
import {
  groupComments,
  buildLineIndex,
  COMMENT_STYLE,
  FORMATTER_LANGUAGES,
  isPlainCommentProse,
  rustdocLineMarker,
  simpleRustdocLine,
} from "./config.mjs";
import { parseComments as parseTS, validateCompilerComments } from "./parsers/typescript.mjs";
import { parseComments as parseRust } from "./parsers/rust.mjs";
import { parseComments as parseCSS } from "./parsers/css.mjs";

const PARSERS = { typescript: parseTS, rust: parseRust, css: parseCSS };

function newlineOf(source) {
  if (source.includes("\r\n")) return "\r\n";
  if (source.includes("\r")) return "\r";
  return "\n";
}

function baseIndentAt(source, lineIndex) {
  const lines = source.split(/\r\n|\r|\n/);
  const line = lines[lineIndex] ?? "";
  const m = line.match(/^[ \t]*/);
  return m ? m[0] : "";
}

function isRustOuterDoc(comment, source) {
  return rustdocLineMarker(source, comment) === "///";
}

function isRustInnerDoc(comment, source) {
  return rustdocLineMarker(source, comment) === "//!";
}

function isDocComment(comment) {
  if (comment.kind === "block") return comment.doc === true;
  if (comment.kind === "line") return comment.doc === true;
  return false;
}

function isProtectedComment(comment) {
  return isSyntaxProtected(comment);
}

/* Removing inline blocks can fuse neighboring code tokens. */
function isInlineBlockComment(comment, source) {
  if (comment.kind !== "block") return false;
  const index = buildLineIndex(source);
  const { lineStarts, lineEnds } = index;

  const startLine = comment.startLine;
  const startBefore = source.slice(lineStarts[startLine - 1], comment.start);
  const endLine = comment.endLine;
  const endAfter = source.slice(comment.end, lineEnds[endLine - 1]);

  return /\S/.test(startBefore) || /\S/.test(endAfter);
}

function stripDocPrefix(text) {
  return text.replace(/^\s*/, "");
}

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
    ]) {
      if (pattern.test(trimmed)) {
        pureSeparator++;
        break;
      }
    }
  }
  return nonEmpty > 0 && pureSeparator === nonEmpty;
}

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

/* Rust also interprets an opening delimiter inside a block as nesting. */
function hasEmbeddedDelimiterHazard(text, language) {
  if (/\*\//.test(text)) return true;
  if (language === "rust" && /\/\*/.test(text)) return true;
  return false;
}

function wrapWords(text, width) {
  const lines = [];
  let line = "";
  for (const word of text.split(" ")) {
    if (word.length > width) return null;
    const next = line ? `${line} ${word}` : word;
    if (line && next.length > width) {
      lines.push(line);
      line = word;
    } else {
      line = next;
    }
  }

  if (line) lines.push(line);
  return lines;
}

function canonicalizeBlock(comment, source) {
  if (isProtectedComment(comment) || isDocComment(comment)) return null;
  if (isInlineBlockComment(comment, source) || /\/\*|\*\//.test(comment.text)) return null;

  const text = comment.text;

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

  const indent = baseIndentAt(source, comment.startLine - 1);
  const stripped = lines.map((line, i) => {
    if (i === 0) return line.replace(/^ /, "");
    const body = line.startsWith(indent) ? line.slice(indent.length) : line;
    return body.replace(/^[ \t]*\*(?:[ \t]|$)/, "");
  });

  const nonEmptyStart = stripped.findIndex((l) => l.trim() !== "");
  if (nonEmptyStart < 0) return null;
  const nonEmptyEnd = stripped.lastIndexOf(stripped.findLast((l) => l.trim() !== ""));

  if (
    nonEmptyStart === 0 &&
    nonEmptyEnd === lines.length - 1 &&
    !lines.slice(1).some((line) => /^[ \t]*\*(?:[ \t]|$)/.test(line))
  )
    return null;

  const result = [];
  for (let li = nonEmptyStart; li <= nonEmptyEnd; li++) {
    const line = stripped[li];
    if (li === nonEmptyStart && li === nonEmptyEnd) {
      result.push(`/* ${line.trim()} */`);
    } else if (li === nonEmptyStart) {
      result.push(`/* ${line.trimEnd()}`);
    } else if (li === nonEmptyEnd) {
      result.push(`${indent}${line.trimEnd()} */`);
    } else {
      result.push(line.trim() ? indent + line : "");
    }
  }

  return result.join(newline);
}

/* Compact simple JSDoc/Rustdoc prose blocks without touching tags, code,
links or other rendering-sensitive documentation syntax. */
function canonicalizeDocBlock(comment, source) {
  if (!isDocComment(comment) || !comment.text.startsWith("*")) return null;
  if (comment.protectionReasons?.some((reason) => reason !== "doc")) return null;
  if (isInlineBlockComment(comment, source)) return null;

  const body = comment.text.slice(1);
  if (/@|```|~~~|https?:\/\/|\/\*|\*\//.test(body)) return null;

  const newline = body.includes("\r\n") ? "\r\n" : body.includes("\r") ? "\r" : "\n";
  const indent = baseIndentAt(source, comment.startLine - 1);
  const lines = body.split(/\r\n|\r|\n/);
  const stripped = lines.map((line, i) => {
    if (i === 0) return line.replace(/^ /, "");
    const part = line.startsWith(indent) ? line.slice(indent.length) : line;
    return part.replace(/^[ \t]*\*(?:[ \t]|$)/, "");
  });

  for (let i = 1; i < lines.length; i++) {
    const line = lines[i];
    if (line.trim() !== "" && !/^[ \t]*\*(?:[ \t]|$)/.test(line)) return null;
  }

  if (stripped.some((line) => /^\s+\S/.test(line) || /\S {2,}$/.test(line))) return null;

  const nonEmptyStart = stripped.findIndex((line) => line.trim() !== "");
  if (nonEmptyStart < 0) return null;
  const nonEmptyEnd = stripped.findLastIndex((line) => line.trim() !== "");
  const content = stripped.slice(nonEmptyStart, nonEmptyEnd + 1);
  if (!content.every((line) => line.trim() === "" || /^\p{L}/u.test(line.trim()))) return null;
  if (!/^[\p{L}\p{M}\p{N}\s',.;:!?()’"/-]*$/u.test(content.join(" "))) return null;

  const result = [`/** ${content[0].trim()}`];
  for (let i = 1; i < content.length; i++) {
    const line = content[i].trim();
    result.push(line ? `${indent}${line}` : "");
  }
  result[result.length - 1] += " */";
  if (result.some((line) => line.length > COMMENT_STYLE.printWidth)) return null;
  return result.join(newline);
}

/* The first line's indentation is outside the replacement span. */
function convertRustOuterDocToBlock(ordinary, source, baseIndent, newline) {
  if (ordinary.length < 1) return null;
  if (ordinary.some((c) => c.trailing || isSyntaxProtected(c) || !simpleRustdocLine(c.text)))
    return null;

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

function convertRustInnerDocToBlock(ordinary, source, baseIndent, newline) {
  if (ordinary.length < 1) return null;
  if (ordinary.some((c) => c.trailing || isSyntaxProtected(c) || !simpleRustdocLine(c.text)))
    return null;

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
    if (
      !/^(?:\r\n|\r|\n)[ \t]*$/.test(between) ||
      baseIndentAt(source, ordinary[i].startLine - 1) !== baseIndent
    )
      return null;
  }

  const texts = ordinary.map((c) => c.text.replace(/^ /, ""));

  for (const t of texts) {
    if (hasEmbeddedDelimiterHazard(t, language) || /^\s*\*/.test(t)) return null;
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
  const used = new Set();

  function markUsed(comment) {
    used.add(comment.start);
  }
  function isUsed(comment) {
    return used.has(comment.start);
  }
  function skip(comment, type, reason) {
    skipped.push({ file, line: comment.startLine, type, reason });
  }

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
        !isPurelyDecorative(c.text),
    );
    if (ordinary.length < 2) continue;

    let consecutive = true;
    for (let i = 1; i < ordinary.length; i++) {
      const between = source.slice(ordinary[i - 1].end, ordinary[i].start);
      if (!/^\s*$/.test(between)) {
        consecutive = false;
        break;
      }
    }
    if (!consecutive) continue;

    const baseIndent = baseIndentAt(source, ordinary[0].startLine - 1);
    const replacement = mergeLineCommentsToBlock(ordinary, source, baseIndent, newline, language);
    if (replacement === null) continue;

    for (const c of ordinary) markUsed(c);
    changes.push({
      start: ordinary[0].start,
      end: ordinary[ordinary.length - 1].end,
      replacement,
      type: "line-to-block",
    });
  }

  for (const block of blocks) {
    if (block.kind !== "line" || block.comments.length !== 1) continue;
    const [c] = block.comments;
    const indent = baseIndentAt(source, c.startLine - 1);
    if (
      c.doc ||
      c.trailing ||
      isUsed(c) ||
      isSyntaxProtected(c) ||
      !/^ ?\p{L}/u.test(c.text) ||
      !isPlainCommentProse(c.text.trim()) ||
      indent.length + c.end - c.start <= COMMENT_STYLE.printWidth
    )
      continue;
    const lines = wrapWords(c.text.trim(), COMMENT_STYLE.printWidth - indent.length - 3);
    if (!lines || lines.length < 2) continue;
    const eol = source.slice(c.end).match(/^(?:\r\n|\r|\n)/)?.[0] ?? newline;
    markUsed(c);
    changes.push({
      start: c.start,
      end: c.end,
      type: "line-to-block-wrap",
      replacement: `/* ${lines.join(eol + indent)} */`,
    });
  }

  if (language === "rust") {
    for (const block of blocks) {
      if (block.kind !== "line") continue;
      const docs = block.comments.filter(
        (c) => c.kind === "line" && isRustOuterDoc(c, source) && !isUsed(c),
      );
      if (docs.length < 1) continue;

      let consecutive = true;
      for (let i = 1; i < docs.length; i++) {
        const between = source.slice(docs[i - 1].end, docs[i].start);
        if (!/^\s*$/.test(between)) {
          consecutive = false;
          break;
        }
      }
      if (!consecutive) continue;

      const baseIndent = baseIndentAt(source, docs[0].startLine - 1);
      const replacement = convertRustOuterDocToBlock(docs, source, baseIndent, newline);
      if (replacement === null) {
        for (const c of docs)
          skip(c, "rust-outer-doc-to-block", "uncertain rustdoc conversion skipped");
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

  if (language === "rust") {
    for (const block of blocks) {
      if (block.kind !== "line") continue;
      const docs = block.comments.filter(
        (c) => c.kind === "line" && isRustInnerDoc(c, source) && !isUsed(c),
      );
      if (docs.length < 1) continue;

      let consecutive = true;
      for (let i = 1; i < docs.length; i++) {
        const between = source.slice(docs[i - 1].end, docs[i].start);
        if (!/^\s*$/.test(between)) {
          consecutive = false;
          break;
        }
      }
      if (!consecutive) continue;

      const baseIndent = baseIndentAt(source, docs[0].startLine - 1);
      const replacement = convertRustInnerDocToBlock(docs, source, baseIndent, newline);
      if (replacement === null) {
        for (const c of docs)
          skip(c, "rust-inner-doc-to-block", "uncertain rustdoc conversion skipped");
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

  for (const comment of comments) {
    if (comment.kind !== "block") continue;
    if (isUsed(comment)) continue;
    if (isPurelyDecorative(comment.text) || extractDecorativeHeading(comment.text) !== null)
      continue;
    const replacement = canonicalizeDocBlock(comment, source) ?? canonicalizeBlock(comment, source);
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

  for (const comment of comments) {
    if (comment.kind !== "line" && comment.kind !== "block") continue;
    if (isUsed(comment)) continue;
    if (isProtectedComment(comment)) continue;
    if (isDocComment(comment)) continue;

    const heading = extractDecorativeHeading(comment.text);
    const decorative = isPurelyDecorative(comment.text);
    if (heading === null && !decorative) continue;
    if (comment.trailing || isInlineBlockComment(comment, source)) {
      skip(
        comment,
        heading === null ? "decorative-remove" : "decorative-heading-strip",
        "Inline decoration requires manual review to avoid changing adjacent code",
      );
      continue;
    }
    if (heading !== null) {
      /* Never convert CSS comments into // comments: CSS only has block
      comments. Keep the block form and just strip the decoration. */
      const replacement = language === "css" ? `/* ${heading} */` : `// ${heading}`;
      markUsed(comment);
      changes.push({
        start: comment.start,
        end: comment.end,
        replacement,
        type: "decorative-heading-strip",
      });
      continue;
    }

    if (decorative) {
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

function applyChanges(source, changes) {
  let output = source;
  for (const change of changes) {
    output = output.slice(0, change.start) + change.replacement + output.slice(change.end);
  }
  return output;
}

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
    if (
      language === "typescript" &&
      (!validateCompilerComments(original, before, "file.tsx").ok ||
        !validateCompilerComments(output, after, "file.tsx").ok)
    ) {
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
    for (const c of before.filter((item) => item.start >= inputOffset && item.end <= edit.start)) {
      expected.push({
        start: outputOffset + c.start - inputOffset,
        end: outputOffset + c.end - inputOffset,
      });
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
    if (edit.replacement)
      expected.push({ start: outputOffset, end: outputOffset + edit.replacement.length });
    outputOffset += edit.replacement.length;
    inputOffset = edit.end;
  }
  const tail = original.slice(inputOffset);
  if (output.slice(outputOffset) !== tail)
    return { safe: false, reason: "Non-comment source content changed" };
  for (const c of before.filter((item) => item.start >= inputOffset)) {
    expected.push({
      start: outputOffset + c.start - inputOffset,
      end: outputOffset + c.end - inputOffset,
    });
  }
  if (
    expected.length !== after.length ||
    expected.some((c, i) => c.start !== after[i].start || c.end !== after[i].end)
  ) {
    return { safe: false, reason: "Re-parsed comment spans differ from proposed edits" };
  }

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
  // Read-only languages: lint only, never transform.
  if (!FORMATTER_LANGUAGES.has(language)) {
    return { output: source, changed: 0, changes: [], skipped: [] };
  }

  const { changes, skipped } = buildChanges(source, comments, blocks ?? [], language, file);
  if (changes.length === 0) return { output: source, changed: 0, changes: [], skipped };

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
      fileResults.push({
        file: result.file,
        changed: 0,
        error: formatted.error,
        skipped: formatted.skipped,
      });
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
