// Rust comment parser.
// Character-by-character state machine that correctly handles:
// - Line comments (//) and block comments (/* */)
// - Nested block comments (/* /* */ */)
// - Raw strings (r"..." / r#"..."# / r##"..."##)
// - Byte strings (b"..." / br"...") and raw byte strings (br#"..."#)
// - Character literals ('a', b'a', '\n') and lifetimes ('a, 'static)
// - Doc comments (///, //!)

import { contentLines, buildLineIndex, lineColFromOffset as offsetToLineCol } from "../config.mjs";

// State constants
const STATE_CODE = 0;
const STATE_LINE_COMMENT = 1;
const STATE_BLOCK_COMMENT = 2;
const STATE_STRING = 3;
const STATE_RAW_STRING = 4;
const STATE_BYTE_STRING = 5;
const STATE_CHAR = 6;
const STATE_LIFETIME = 7;

const CR = "\r".charCodeAt(0);
const LF = "\n".charCodeAt(0);
const SLASH = "/".charCodeAt(0);
const ASTERISK = "*".charCodeAt(0);
const BACKSLASH = "\\".charCodeAt(0);
const SINGLE_QUOTE = "'".charCodeAt(0);
const DOUBLE_QUOTE = '"'.charCodeAt(0);
const LOWER_B = "b".charCodeAt(0);
const LOWER_R = "r".charCodeAt(0);
const HASH = "#".charCodeAt(0);

// Helper: is identifier start character (Rust)
function isIdentStart(ch) {
  return (ch >= 65 && ch <= 90) || (ch >= 97 && ch <= 122) || ch === 95; // A-Z, a-z, _
}

// Helper: is identifier character
function isIdentChar(ch) {
  return isIdentStart(ch) || (ch >= 48 && ch <= 57); // plus 0-9
}

// Helper: is line terminator
function isLineTerminator(ch) {
  return ch === CR || ch === LF;
}

export function parseComments(source) {
  const comments = [];
  const index = buildLineIndex(source);
  const { lines, lineStarts } = index;

  function lineColFromOffset(pos) {
    return offsetToLineCol(index, pos);
  }

  let state = STATE_CODE;
  let blockDepth = 0;
  let blockStart = -1;
  let blockBuffer = "";
  let lineCommentStart = -1;
  let lineCommentText = "";
  let lineCommentDoc = false;
  let blockDoc = false;
  let rawHashCount = 0;
  let i = 0;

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
    blockDepth = 0;
    blockDoc = false;
  }

  function flushLine() {
    if (lineCommentStart >= 0) {
      comments.push({
        kind: "line",
        text: lineCommentText,
        doc: lineCommentDoc,
        start: lineCommentStart,
        end: i,
        startLine: lineColFromOffset(lineCommentStart).line,
        endLine: lineColFromOffset(i).line,
        trailing: false,
      });
    }
    lineCommentText = "";
    lineCommentStart = -1;
    lineCommentDoc = false;
  }

  while (i < source.length) {
    const ch = source.charCodeAt(i);
    const next = i + 1 < source.length ? source.charCodeAt(i + 1) : -1;
    const next2 = i + 2 < source.length ? source.charCodeAt(i + 2) : -1;

    if (state === STATE_LINE_COMMENT) {
      if (isLineTerminator(ch)) {
        flushLine();
        state = STATE_CODE;
      } else {
        lineCommentText += String.fromCharCode(ch);
      }
      i++;
      continue;
    }

    if (state === STATE_BLOCK_COMMENT) {
      if (ch === SLASH && next === ASTERISK) {
        // Nested block comment start
        blockDepth++;
        blockBuffer += "/*";
        i += 2;
        continue;
      }
      if (ch === ASTERISK && next === SLASH) {
        blockDepth--;
        if (blockDepth > 0) {
          // Keep delimiters of nested comments in the inner text.
          blockBuffer += "*/";
        }
        i += 2;
        if (blockDepth === 0) {
          flushBlock();
          state = STATE_CODE;
        }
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
      if (ch === DOUBLE_QUOTE) {
        state = STATE_CODE;
      }
      i++;
      continue;
    }

    if (state === STATE_RAW_STRING) {
      // Raw string ends with " followed by the same number of # as the opening
      if (ch === DOUBLE_QUOTE) {
        let hashCount = 0;
        let j = i + 1;
        while (j < source.length && source.charCodeAt(j) === HASH) {
          hashCount++;
          j++;
        }
        if (hashCount === rawHashCount) {
          state = STATE_CODE;
          i = j;
          continue;
        }
      }
      i++;
      continue;
    }

    if (state === STATE_BYTE_STRING) {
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

    if (state === STATE_CHAR) {
      if (ch === BACKSLASH) {
        i += 2;
        continue;
      }
      if (ch === SINGLE_QUOTE) {
        state = STATE_CODE;
      }
      i++;
      continue;
    }

    if (state === STATE_LIFETIME) {
      // Lifetime ends at non-identifier character
      if (!isIdentChar(ch)) {
        state = STATE_CODE;
        // Don't consume this char - reprocess in code state
        continue;
      }
      i++;
      continue;
    }

    // STATE_CODE
    if (ch === SINGLE_QUOTE) {
      // Character literal vs lifetime. A lifetime is a quote followed by an
      // identifier with no closing quote immediately after that identifier.
      let j = i + 1;
      if (j < source.length && isIdentStart(source.charCodeAt(j))) {
        j++;
        while (j < source.length && isIdentChar(source.charCodeAt(j))) j++;
        if (!(j < source.length && source.charCodeAt(j) === SINGLE_QUOTE)) {
          state = STATE_LIFETIME;
          i += 2;
          continue;
        }
      }
      state = STATE_CHAR;
      i++;
      continue;
    }

    // Raw byte strings: br"..." and br#"..."# (and more hashes).
    if (ch === LOWER_B && next === LOWER_R) {
      let j = i + 2;
      let hashCount = 0;
      while (j < source.length && source.charCodeAt(j) === HASH) {
        hashCount++;
        j++;
      }
      if (j < source.length && source.charCodeAt(j) === DOUBLE_QUOTE) {
        rawHashCount = hashCount;
        state = STATE_RAW_STRING;
        i = j + 1;
        continue;
      }
    }

    // Raw strings: r"..." and r#"..."# (and more hashes).
    if (ch === LOWER_R) {
      let j = i + 1;
      let hashCount = 0;
      while (j < source.length && source.charCodeAt(j) === HASH) {
        hashCount++;
        j++;
      }
      if (j < source.length && source.charCodeAt(j) === DOUBLE_QUOTE) {
        rawHashCount = hashCount;
        state = STATE_RAW_STRING;
        i = j + 1;
        continue;
      }
    }

    // Byte strings: b"..."
    if (ch === LOWER_B && next === DOUBLE_QUOTE) {
      state = STATE_BYTE_STRING;
      i += 2;
      continue;
    }

    if (ch === DOUBLE_QUOTE) {
      state = STATE_STRING;
      i++;
      continue;
    }

    if (ch === SLASH && next === SLASH) {
      // Line comment. /// and //! are doc comments; the third marker is not
      // part of the normalized text.
      const third = i + 2 < source.length ? source.charCodeAt(i + 2) : -1;
      lineCommentDoc = third === SLASH || third === 33;
      lineCommentStart = i;
      lineCommentText = "";
      state = STATE_LINE_COMMENT;
      i += lineCommentDoc ? 3 : 2;
      continue;
    }

    if (ch === SLASH && next === ASTERISK) {
      // Block comment. /** and /*! are doc comments.
      const third = i + 2 < source.length ? source.charCodeAt(i + 2) : -1;
      blockDoc = third === ASTERISK || third === 33;
      blockStart = i;
      blockBuffer = "";
      blockDepth = 1;
      state = STATE_BLOCK_COMMENT;
      i += 2;
      continue;
    }

    // Division operator or other - not a comment
    i++;
  }

  // Flush unclosed comments at EOF
  flushLine();
  flushBlock();

  // Determine trailing: comment is trailing if there's non-whitespace code before it on the same line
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
  return "rust";
}
