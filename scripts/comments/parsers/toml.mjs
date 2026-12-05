/* TOML comment parser.
Character-by-character state machine that correctly handles:
- Line comments (# to end of line)
- Basic strings ("..."), literal strings ('...'), multi-line strings
("""...""" and '''...''') so # inside strings is not a comment
- Backslash escapes inside basic strings */

import { contentLines, buildLineIndex, lineColFromOffset as offsetToLineCol } from "../config.mjs";

const CR = "\r".charCodeAt(0);
const LF = "\n".charCodeAt(0);
const HASH = "#".charCodeAt(0);
const BACKSLASH = "\\".charCodeAt(0);
const SINGLE_QUOTE = "'".charCodeAt(0);
const DOUBLE_QUOTE = '"'.charCodeAt(0);

const STATE_CODE = 0;
const STATE_LINE_COMMENT = 1;
const STATE_STRING = 2; // basic string, backslash escapes
const STATE_LITERAL = 3; // literal string, '' is an escaped quote
const STATE_TRIPLE_DOUBLE = 4;
const STATE_TRIPLE_SINGLE = 5;

function isLineTerminator(ch) {
  return ch === CR || ch === LF;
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
  let tripleQuote = -1;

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
    const next2 = i + 2 < source.length ? source.charCodeAt(i + 2) : -1;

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

    if (state === STATE_STRING) {
      if (ch === BACKSLASH) {
        i += 2;
        continue;
      }
      if (ch === stringQuote) {
        state = STATE_CODE;
      }
      i++;
      continue;
    }

    if (state === STATE_LITERAL) {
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

    if (state === STATE_TRIPLE_DOUBLE || state === STATE_TRIPLE_SINGLE) {
      const quote = state === STATE_TRIPLE_DOUBLE ? DOUBLE_QUOTE : SINGLE_QUOTE;
      if (state === STATE_TRIPLE_DOUBLE && ch === BACKSLASH) {
        i += 2;
        continue;
      }
      if (ch === quote && next === quote && next2 === quote) {
        i += 3;
        state = STATE_CODE;
        continue;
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
      lineCommentStart = i;
      lineCommentText = "";
      state = STATE_LINE_COMMENT;
      i++;
      continue;
    }

    if (ch === DOUBLE_QUOTE) {
      if (next === DOUBLE_QUOTE && next2 === DOUBLE_QUOTE) {
        state = STATE_TRIPLE_DOUBLE;
        i += 3;
        continue;
      }
      stringQuote = DOUBLE_QUOTE;
      state = STATE_STRING;
      i++;
      continue;
    }

    if (ch === SINGLE_QUOTE) {
      if (next === SINGLE_QUOTE && next2 === SINGLE_QUOTE) {
        state = STATE_TRIPLE_SINGLE;
        i += 3;
        continue;
      }
      stringQuote = SINGLE_QUOTE;
      state = STATE_LITERAL;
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
  return "toml";
}
