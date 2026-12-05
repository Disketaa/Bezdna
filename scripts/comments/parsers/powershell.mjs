/* PowerShell comment parser.
Character-by-character state machine that correctly handles:
- Line comments (# to end of line)
- Block comments (<# ... #>) including multi-line
- Single and double quoted strings (backtick escapes) so # inside strings is not a comment
- Comment-based help blocks (.SYNOPSIS, .DESCRIPTION, etc.) reported with doc: true */

import { contentLines, buildLineIndex, lineColFromOffset as offsetToLineCol } from "../config.mjs";

const CR = "\r".charCodeAt(0);
const LF = "\n".charCodeAt(0);
const HASH = "#".charCodeAt(0);
const LT = "<".charCodeAt(0);
const GT = ">".charCodeAt(0);
const BACKTICK = "`".charCodeAt(0);
const SINGLE_QUOTE = "'".charCodeAt(0);
const DOUBLE_QUOTE = '"'.charCodeAt(0);

const STATE_CODE = 0;
const STATE_LINE_COMMENT = 1;
const STATE_BLOCK_COMMENT = 2;
const STATE_STRING = 3;

const HELP_KEYWORD_RE = /(?:^|\r?\n)\s*\.(SYNOPSIS|DESCRIPTION|PARAMETER|EXAMPLE|INPUTS|OUTPUTS|NOTES|LINK|COMPONENT|ROLE|FUNCTIONALITY)\b/i;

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

  let blockStart = -1;
  let blockBuffer = "";
  let blockDoc = false;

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

    if (state === STATE_BLOCK_COMMENT) {
      if (ch === HASH && next === GT) {
        blockDoc = HELP_KEYWORD_RE.test(blockBuffer);
        i += 2;
        flushBlock();
        state = STATE_CODE;
        continue;
      }
      blockBuffer += String.fromCharCode(ch);
      i++;
      continue;
    }

    if (state === STATE_STRING) {
      if (ch === BACKTICK) {
        i += 2;
        continue;
      }
      if (ch === stringQuote) {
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
      lineCommentStart = i;
      lineCommentText = "";
      state = STATE_LINE_COMMENT;
      i++;
      continue;
    }

    if (ch === LT && next === HASH) {
      blockStart = i;
      blockBuffer = "";
      blockDoc = false;
      state = STATE_BLOCK_COMMENT;
      i += 2;
      continue;
    }

    if (ch === SINGLE_QUOTE || ch === DOUBLE_QUOTE) {
      stringQuote = ch;
      state = STATE_STRING;
      i++;
      continue;
    }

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
  return "powershell";
}
