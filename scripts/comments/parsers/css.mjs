// CSS comment parser.
// Character-by-character state machine that correctly handles:
// - Block comments (/* */) - CSS only has block comments
// - Single and double quoted strings
// - url() contents
// - Does NOT incorrectly treat comment-like sequences inside strings as comments

import { contentLines, buildLineIndex, lineColFromOffset as offsetToLineCol } from "../config.mjs";

const CR = "\r".charCodeAt(0);
const LF = "\n".charCodeAt(0);
const SLASH = "/".charCodeAt(0);
const ASTERISK = "*".charCodeAt(0);
const BACKSLASH = "\\".charCodeAt(0);
const SINGLE_QUOTE = "'".charCodeAt(0);
const DOUBLE_QUOTE = '"'.charCodeAt(0);
const LPAREN = "(".charCodeAt(0);
const RPAREN = ")".charCodeAt(0);

const STATE_CODE = 0;
const STATE_BLOCK_COMMENT = 1;
const STATE_STRING = 2;
const STATE_URL = 3;
const STATE_URL_STRING = 4;

export function parseComments(source) {
  const comments = [];
  const index = buildLineIndex(source);
  const { lines, lineStarts } = index;

  function lineColFromOffset(pos) {
    return offsetToLineCol(index, pos);
  }

  let state = STATE_CODE;
  let stringQuote = -1;
  let blockStart = -1;
  let blockBuffer = "";
  let i = 0;

  function flushBlock() {
    if (blockStart >= 0) {
      comments.push({
        kind: "block",
        text: blockBuffer,
        doc: false,
        start: blockStart,
        end: i,
        startLine: lineColFromOffset(blockStart).line,
        endLine: lineColFromOffset(i).line,
        trailing: false,
      });
    }
    blockBuffer = "";
    blockStart = -1;
  }

  while (i < source.length) {
    const ch = source.charCodeAt(i);
    const next = i + 1 < source.length ? source.charCodeAt(i + 1) : -1;

    if (state === STATE_BLOCK_COMMENT) {
      if (ch === ASTERISK && next === SLASH) {
        comments.push({
          kind: "block",
          text: blockBuffer,
          doc: false,
          start: blockStart,
          end: i + 2,
          startLine: lineColFromOffset(blockStart).line,
          endLine: lineColFromOffset(i + 2).line,
          trailing: false,
        });
        blockBuffer = "";
        blockStart = -1;
        state = STATE_CODE;
        i += 2;
        continue;
      }
      blockBuffer += String.fromCharCode(ch);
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

    if (state === STATE_URL) {
      if (ch === BACKSLASH) {
        i += 2;
        continue;
      }
      if (ch === SINGLE_QUOTE || ch === DOUBLE_QUOTE) {
        stringQuote = ch;
        state = STATE_URL_STRING;
        i++;
        continue;
      }
      if (ch === RPAREN) {
        state = STATE_CODE;
      }
      i++;
      continue;
    }

    if (state === STATE_URL_STRING) {
      if (ch === BACKSLASH) {
        i += 2;
        continue;
      }
      if (ch === stringQuote) {
        state = STATE_URL;
      }
      i++;
      continue;
    }

    // STATE_CODE
    if (ch === SINGLE_QUOTE || ch === DOUBLE_QUOTE) {
      stringQuote = ch;
      state = STATE_STRING;
      i++;
      continue;
    }

    // Check for url( case-insensitively.
    if (
      (ch === 117 || ch === 85) && // u / U
      (next === 114 || next === 82) && // r / R
      i + 2 < source.length &&
      (source.charCodeAt(i + 2) === 108 || source.charCodeAt(i + 2) === 76) && // l / L
      i + 3 < source.length &&
      source.charCodeAt(i + 3) === LPAREN
    ) {
      state = STATE_URL;
      i += 4;
      continue;
    }

    if (ch === SLASH && next === ASTERISK) {
      blockStart = i;
      blockBuffer = "";
      state = STATE_BLOCK_COMMENT;
      i += 2;
      continue;
    }

    i++;
  }

  // Flush unclosed block comment at EOF
  flushBlock();

  // Determine trailing: CSS block comments can be trailing too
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
  return "css";
}
