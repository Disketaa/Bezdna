/* HTML comment parser.
Character-by-character state machine that correctly handles:
- Block comments (<!-- ... -->) including multi-line
- Attribute values so <!-- inside attribute values is not a comment start */

import { contentLines, buildLineIndex, lineColFromOffset as offsetToLineCol } from "../config.mjs";

const CR = "\r".charCodeAt(0);
const LF = "\n".charCodeAt(0);
const LT = "<".charCodeAt(0);
const GT = ">".charCodeAt(0);
const HASH = "#".charCodeAt(0); // !
const MINUS = "-".charCodeAt(0);
const BANG = "!".charCodeAt(0);
const QUESTION = "?".charCodeAt(0);
const SLASH = "/".charCodeAt(0);
const DOUBLE_QUOTE = '"'.charCodeAt(0);
const SINGLE_QUOTE = "'".charCodeAt(0);
const SPACE = " ".charCodeAt(0);
const TAB = "\t".charCodeAt(0);

const STATE_CODE = 0;
const STATE_TAG = 1;
const STATE_ATTR_DOUBLE = 2;
const STATE_ATTR_SINGLE = 3;
const STATE_COMMENT = 4;
const STATE_CDATA = 5;

const SUBSTANTIAL_LENGTH = 10;

function isLineTerminator(ch) {
  return ch === CR || ch === LF;
}

function isSpaceTab(ch) {
  return ch === SPACE || ch === TAB;
}

function isTagStartChar(ch) {
  return (ch >= 65 && ch <= 90) || (ch >= 97 && ch <= 122) || ch === BANG || ch === QUESTION || ch === SLASH; // letter or ! ? /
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

  let blockStart = -1;
  let blockBuffer = "";

  function flushBlock() {
    if (blockStart >= 0) {
      const text = blockBuffer;
      comments.push({
        kind: "block",
        text: text,
        doc: text.trim().length >= SUBSTANTIAL_LENGTH,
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
    const next2 = i + 2 < source.length ? source.charCodeAt(i + 2) : -1;
    const next3 = i + 3 < source.length ? source.charCodeAt(i + 3) : -1;

    if (state === STATE_TAG) {
      if (ch === GT) {
        state = STATE_CODE;
        i++;
        continue;
      }
      if (ch === DOUBLE_QUOTE) {
        state = STATE_ATTR_DOUBLE;
        i++;
        continue;
      }
      if (ch === SINGLE_QUOTE) {
        state = STATE_ATTR_SINGLE;
        i++;
        continue;
      }
      if (ch === LT && next === BANG && next2 === 91 && next3 === 67) { // <![CDATA[
        state = STATE_CDATA;
        i += 9;
        continue;
      }
      i++;
      continue;
    }

    if (state === STATE_ATTR_DOUBLE) {
      if (ch === DOUBLE_QUOTE) {
        state = STATE_TAG;
      }
      i++;
      continue;
    }

    if (state === STATE_ATTR_SINGLE) {
      if (ch === SINGLE_QUOTE) {
        state = STATE_TAG;
      }
      i++;
      continue;
    }

    if (state === STATE_CDATA) {
      if (ch === MINUS && next === MINUS && next2 === GT) { // ]]>
        state = STATE_TAG;
        i += 3;
        continue;
      }
      i++;
      continue;
    }

    if (state === STATE_COMMENT) {
      if (ch === MINUS && next === MINUS && next2 === GT) {
        i += 3;
        flushBlock();
        state = STATE_CODE;
        continue;
      }
      blockBuffer += String.fromCharCode(ch);
      i++;
      continue;
    }

    // STATE_CODE
    if (isLineTerminator(ch)) {
      i++;
      continue;
    }

    if (ch === LT) {
      if (next === BANG && next2 === MINUS && next3 === MINUS) { // <!--
        blockStart = i;
        blockBuffer = "";
        state = STATE_COMMENT;
        i += 4;
        continue;
      }
      if (isTagStartChar(next)) {
        state = STATE_TAG;
      }
      i++;
      continue;
    }

    i++;
  }

  // Flush unclosed comment at EOF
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
  return "html";
}
