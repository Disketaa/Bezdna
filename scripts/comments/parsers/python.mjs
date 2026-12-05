/* Python comment parser.
Character-by-character state machine that correctly handles:
- Line comments (# to end of line)
- Docstrings ("""...""" and '''...''') reported as block comments with doc: true
- Single, double, and triple-quoted strings so # inside strings is not a comment
- Backslash escapes inside strings */

import { contentLines, buildLineIndex, lineColFromOffset as offsetToLineCol } from "../config.mjs";

const CR = "\r".charCodeAt(0);
const LF = "\n".charCodeAt(0);
const HASH = "#".charCodeAt(0);
const BACKSLASH = "\\".charCodeAt(0);
const SINGLE_QUOTE = "'".charCodeAt(0);
const DOUBLE_QUOTE = '"'.charCodeAt(0);
const COLON = ":".charCodeAt(0);
const SPACE = " ".charCodeAt(0);
const TAB = "\t".charCodeAt(0);

const STATE_CODE = 0;
const STATE_LINE_COMMENT = 1;
const STATE_STRING = 2;
const STATE_TRIPLE_DOUBLE = 3;
const STATE_TRIPLE_SINGLE = 4;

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

  let blockStart = -1;
  let blockBuffer = "";
  let blockDoc = false;

  let stringQuote = -1;

  let docAllowed = true; // next string literal at line start may be a docstring
  let lineEndsWithColon = false; // last non-ws code char on this line is ':'
  let atLineStart = true; // only whitespace seen on this line so far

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

  function flushBlock() {
    if (blockStart >= 0) {
      comments.push({
        kind: "block",
        text: blockBuffer,
        doc: blockDoc,
        start: blockStart,
        end: i,
        startLine: lineColFromOffset(blockStart).line,
        endLine: lineColFromOffset(i).line,
        trailing: false,
      });
    }
    blockBuffer = "";
    blockStart = -1;
    blockDoc = false;
  }

  while (i < source.length) {
    const ch = source.charCodeAt(i);
    const next = i + 1 < source.length ? source.charCodeAt(i + 1) : -1;
    const next2 = i + 2 < source.length ? source.charCodeAt(i + 2) : -1;

    if (state === STATE_LINE_COMMENT) {
      if (isLineTerminator(ch)) {
        flushLine();
        state = STATE_CODE;
        atLineStart = true;
        lineEndsWithColon = false;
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

    if (state === STATE_TRIPLE_DOUBLE || state === STATE_TRIPLE_SINGLE) {
      const quote = state === STATE_TRIPLE_DOUBLE ? DOUBLE_QUOTE : SINGLE_QUOTE;
      if (ch === BACKSLASH) {
        i += 2;
        continue;
      }
      if (ch === quote && next === quote && next2 === quote) {
        i += 3;
        if (blockStart >= 0) {
          flushBlock();
        }
        state = STATE_CODE;
        continue;
      }
      if (blockStart >= 0) {
        blockBuffer += String.fromCharCode(ch);
      }
      i++;
      continue;
    }

    // STATE_CODE
    if (isLineTerminator(ch)) {
      if (lineEndsWithColon) docAllowed = true;
      atLineStart = true;
      lineEndsWithColon = false;
      i++;
      continue;
    }

    if (isSpaceTab(ch)) {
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

    if (ch === DOUBLE_QUOTE || ch === SINGLE_QUOTE) {
      const quote = ch;
      const triple = next === quote && next2 === quote;
      if (triple) {
        const isDoc = atLineStart && docAllowed;
        if (isDoc) {
          blockStart = i;
          blockBuffer = "";
          blockDoc = true;
          docAllowed = false;
        }
        atLineStart = false;
        state = quote === DOUBLE_QUOTE ? STATE_TRIPLE_DOUBLE : STATE_TRIPLE_SINGLE;
        i += 3;
        continue;
      }
      atLineStart = false;
      stringQuote = quote;
      state = STATE_STRING;
      i++;
      continue;
    }

    if (ch === COLON) {
      lineEndsWithColon = true;
      i++;
      continue;
    }

    docAllowed = false;
    i++;
  }

  // Flush unclosed comments at EOF
  flushLine();
  if (blockStart >= 0) {
    flushBlock();
  }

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
  return "python";
}
