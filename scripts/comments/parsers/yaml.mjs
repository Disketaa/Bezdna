/* YAML comment parser.
Character-by-character state machine that correctly handles:
- Line comments (# to end of line, only when preceded by whitespace or at line start)
- Single and double quoted strings so # inside strings is not a comment */

import { contentLines, buildLineIndex, lineColFromOffset as offsetToLineCol } from "../config.mjs";

const CR = "\r".charCodeAt(0);
const LF = "\n".charCodeAt(0);
const HASH = "#".charCodeAt(0);
const BACKSLASH = "\\".charCodeAt(0);
const SINGLE_QUOTE = "'".charCodeAt(0);
const DOUBLE_QUOTE = '"'.charCodeAt(0);
const SPACE = " ".charCodeAt(0);
const TAB = "\t".charCodeAt(0);

const STATE_CODE = 0;
const STATE_LINE_COMMENT = 1;
const STATE_SINGLE = 2;
const STATE_DOUBLE = 3;

function isLineTerminator(ch) {
  return ch === CR || ch === LF;
}

function isSpaceTab(ch) {
  return ch === SPACE || ch === TAB;
}

export function parseComments(source, filePath) {
  const comments = [];
  const index = buildLineIndex(source);
  const { lines, lineStarts } = index;

  function lineColFromOffset(pos) {
    return offsetToLineCol(index, pos);
  }

  let state = STATE_CODE;
  let i = 0;

  let lineCommentStart = -1;
  let lineCommentText = "";

  let stringQuote = -1;

  function flushLine() {
    if (lineCommentStart >= 0) {
      comments.push({
        kind: "line",
        text: lineCommentText,
        doc: false,
        start: lineCommentStart,
        end: i,
        startLine: lineColFromOffset(lineCommentStart).line,
        endLine: lineColFromOffset(i).line,
        trailing: false,
      });
    }
    lineCommentText = "";
    lineCommentStart = -1;
  }

  while (i < source.length) {
    const ch = source.charCodeAt(i);
    const next = i + 1 < source.length ? source.charCodeAt(i + 1) : -1;
    const prev = i > 0 ? source.charCodeAt(i - 1) : -1;

    if (state === STATE_LINE_COMMENT) {
      if (isLineTerminator(ch)) {
        flushLine();
        state = STATE_CODE;
        i++;
        continue;
      }
      lineCommentText += String.fromCharCode(ch);
      i++;
      continue;
    }

    if (state === STATE_SINGLE) {
      if (ch === SINGLE_QUOTE && next === SINGLE_QUOTE) {
        i += 2;
        continue;
      }
      if (ch === SINGLE_QUOTE) {
        state = STATE_CODE;
      }
      i++;
      continue;
    }

    if (state === STATE_DOUBLE) {
      if (ch === BACKSLASH) {
        i += 2;
        continue;
      }
      if (ch === DOUBLE_QUOTE) {
        state = STATE_CODE;
      }
      i++;
      continue;
    }

    // STATE_CODE
    if (isLineTerminator(ch)) {
      i++;
      continue;
    }

    if (ch === HASH) {
      // YAML comments start at line start or after whitespace.
      if (i === 0 || isSpaceTab(prev) || prev === CR || prev === LF) {
        lineCommentStart = i;
        lineCommentText = "";
        state = STATE_LINE_COMMENT;
      }
      i++;
      continue;
    }

    if (ch === SINGLE_QUOTE) {
      stringQuote = SINGLE_QUOTE;
      state = STATE_SINGLE;
      i++;
      continue;
    }

    if (ch === DOUBLE_QUOTE) {
      stringQuote = DOUBLE_QUOTE;
      state = STATE_DOUBLE;
      i++;
      continue;
    }

    i++;
  }

  // Flush unclosed line comment at EOF
  flushLine();

  // Determine trailing and contentLines
  for (const comment of comments) {
    const lineText = lines[comment.startLine - 1] || "";
    const lineStart = lineStarts[comment.startLine - 1] ?? 0;
    const beforeComment = lineText.slice(0, comment.start - lineStart);
    comment.trailing = beforeComment.trim().length > 0;
    comment.contentLines = contentLines(comment.text);
  }

  return comments;
}

export function language() {
  return "yaml";
}
