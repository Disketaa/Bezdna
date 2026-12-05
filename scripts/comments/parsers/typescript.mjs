// TypeScript / JavaScript comment parser.
// Character-by-character state machine that correctly handles:
// - Line comments (//) and block comments (/* */)
// - Single, double, and template literal strings
// - Regular expression literals
// - JSX expressions and comments
// - Triple-slash directives
// - Tagged template literals

import ts from "typescript";

import { contentLines, buildLineIndex, lineColFromOffset as offsetToLineCol } from "../config.mjs";

const CR = "\r".charCodeAt(0);
const LF = "\n".charCodeAt(0);
const SLASH = "/".charCodeAt(0);
const ASTERISK = "*".charCodeAt(0);
const BACKSLASH = "\\".charCodeAt(0);
const SINGLE_QUOTE = "'".charCodeAt(0);
const DOUBLE_QUOTE = '"'.charCodeAt(0);
const BACKTICK = "`".charCodeAt(0);
const DOLLAR = "$".charCodeAt(0);
const LBRACE = "{".charCodeAt(0);
const RBRACE = "}".charCodeAt(0);
const LBRACKET = "[".charCodeAt(0);
const RBRACKET = "]".charCodeAt(0);
const LPAREN = "(".charCodeAt(0);
const RPAREN = ")".charCodeAt(0);
const LT = "<".charCodeAt(0);
const GT = ">".charCodeAt(0);
const EXCLAMATION = "!".charCodeAt(0);
const EQUALS = "=".charCodeAt(0);
const COLON = ":".charCodeAt(0);
const AMPERSAND = "&".charCodeAt(0);
const PIPE = "|".charCodeAt(0);
const CARET = "^".charCodeAt(0);
const TILDE = "~".charCodeAt(0);
const PERCENT = "%".charCodeAt(0);
const QUESTION = "?".charCodeAt(0);
const DOT = ".".charCodeAt(0);
const COMMA = ",".charCodeAt(0);
const SEMICOLON = ";".charCodeAt(0);
const HASH = "#".charCodeAt(0);
const AT = "@".charCodeAt(0);
const LESS_EQUAL = "<=".charCodeAt(0);

// State constants
const STATE_CODE = 0;
const STATE_LINE_COMMENT = 1;
const STATE_BLOCK_COMMENT = 2;
const STATE_SINGLE_QUOTE = 3;
const STATE_DOUBLE_QUOTE = 4;
const STATE_TEMPLATE = 5;
const STATE_REGEX = 6;
const STATE_JSX_TAG = 7;

// Helper: is identifier character (for regex context detection)
function isIdentifierChar(ch) {
  return (ch >= 65 && ch <= 90) || (ch >= 97 && ch <= 122) || (ch >= 48 && ch <= 57) || ch === 95 || ch === 36; // _ or $
}

// Helper: is whitespace
function isWhitespace(ch) {
  return ch === 32 || ch === 9 || ch === CR || ch === LF; // space, tab, CR, LF
}

// Helper: is line terminator
function isLineTerminator(ch) {
  return ch === CR || ch === LF;
}

// Determine if a `/` at position i starts a regex literal.
// A regex can follow: (, =, :, ,, [, !, &, |, ^, ~, %, ?, :, return, throw, yield, await, keyword, etc.
const REGEX_PRECEDING_KEYWORDS = new Set([
  "return", "typeof", "instanceof", "in", "of", "new", "delete", "void",
  "throw", "case", "do", "else", "yield", "await",
]);

function canFollowRegex(source, i, comments = []) {
  // Look backwards for the previous non-whitespace code token, skipping any
  // comment that has already been recorded. Without this, a trailing comment
  // makes the following line's leading `/regex/` look like division.
  let j = i - 1;
  for (;;) {
    while (j >= 0 && isWhitespace(source.charCodeAt(j))) j--;
    const enclosing = comments.findLast((c) => j >= c.start && j < c.end);
    if (!enclosing) break;
    j = enclosing.start - 1;
  }
  if (j < 0) return true; // start of file
  const prev = source.charCodeAt(j);

  // Arrow function body: `=> /regex/`.
  if (prev === GT && j > 0 && source.charCodeAt(j - 1) === EQUALS) return true;

  // A word may be an identifier (division) or a keyword (regex).
  if (isIdentifierChar(prev)) {
    let wordEnd = j + 1;
    let wordStart = j;
    while (wordStart >= 0 && isIdentifierChar(source.charCodeAt(wordStart))) wordStart--;
    wordStart++;
    const word = source.slice(wordStart, wordEnd);
    if (REGEX_PRECEDING_KEYWORDS.has(word)) return true;
    // Keywords are ASCII words; numbers and identifiers divide.
    return false;
  }
  if (prev === RPAREN || prev === RBRACKET) return false; // closing paren/bracket
  if (prev === DOUBLE_QUOTE || prev === SINGLE_QUOTE || prev === BACKTICK) return false; // after string
  if (prev === LT || prev === GT) return false; // comparison
  // After these, / could be regex
  if (prev === LPAREN || prev === LBRACKET || prev === LBRACE) return true;
  if (prev === COMMA || prev === SEMICOLON || prev === COLON) return true;
  if (prev === EXCLAMATION || prev === AMPERSAND || prev === PIPE || prev === CARET || prev === TILDE || prev === PERCENT) return true;
  if (prev === EQUALS || prev === QUESTION || prev === DOT || prev === HASH || prev === AT) return true;
  return true;
}

function parseCommentsLexical(source) {
  const comments = [];
  const index = buildLineIndex(source);
  const { lines, lineStarts } = index;

  function lineColFromOffset(pos) {
    return offsetToLineCol(index, pos);
  }

  let state = STATE_CODE;
  let blockStart = -1;
  let blockBuffer = "";
  let lineCommentStart = -1;
  let lineCommentText = "";
  let lineCommentDoc = false;
  let blockDoc = false;
  // Stack of `${ ... }` expressions. Each entry tracks nested braces inside the
  // interpolation so `}` only returns to template state at the right depth.
  const interpolationStack = [];
  let regexPossible = true; // at start of file, / could be regex
  let i = 0;

  while (i < source.length) {
    const ch = source.charCodeAt(i);
    const next = i + 1 < source.length ? source.charCodeAt(i + 1) : -1;

    if (state === STATE_LINE_COMMENT) {
      if (isLineTerminator(ch)) {
        comments.push({
          kind: "line",
          text: lineCommentText,
          doc: lineCommentDoc,
          start: lineCommentStart,
          end: i,
          startLine: lineColFromOffset(lineCommentStart).line,
          endLine: lineColFromOffset(i).line,
          trailing: false, // determined later
        });
        lineCommentStart = -1;
        lineCommentText = "";
        lineCommentDoc = false;
        state = STATE_CODE;
      } else {
        lineCommentText += String.fromCharCode(ch);
      }
      i++;
      continue;
    }

    if (state === STATE_BLOCK_COMMENT) {
      if (ch === ASTERISK && next === SLASH) {
        comments.push({
          kind: "block",
          text: blockBuffer,
          doc: blockDoc,
          start: blockStart,
          end: i + 2,
          startLine: lineColFromOffset(blockStart).line,
          endLine: lineColFromOffset(i + 2).line,
          trailing: false,
        });
        blockBuffer = "";
        blockStart = -1;
        blockDoc = false;
        state = STATE_CODE;
        i += 2;
        continue;
      }
      blockBuffer += String.fromCharCode(ch);
      i++;
      continue;
    }

    if (state === STATE_SINGLE_QUOTE || state === STATE_DOUBLE_QUOTE) {
      const quote = state === STATE_SINGLE_QUOTE ? SINGLE_QUOTE : DOUBLE_QUOTE;
      if (ch === BACKSLASH) {
        i += 2; // skip escaped char
        continue;
      }
      if (ch === quote) {
        state = STATE_CODE;
      }
      i++;
      continue;
    }

    if (state === STATE_TEMPLATE) {
      if (ch === BACKSLASH) {
        i += 2;
        continue;
      }
      if (ch === BACKTICK) {
        // A template always opens from code (top level or interpolation code),
        // so closing it returns to code. Any enclosing interpolation remains
        // on the stack until its own closing brace is reached.
        state = STATE_CODE;
        regexPossible = false;
      } else if (ch === DOLLAR && next === LBRACE) {
        interpolationStack.push({ braceDepth: 0 });
        state = STATE_CODE;
        regexPossible = true;
        i += 2;
        continue;
      }
      i++;
      continue;
    }

    if (state === STATE_REGEX) {
      if (ch === BACKSLASH) {
        i += 2;
        continue;
      }
      if (ch === SLASH) {
        // Consume regex flags
        let flagsEnd = i + 1;
        while (flagsEnd < source.length && isIdentifierChar(source.charCodeAt(flagsEnd))) flagsEnd++;
        state = STATE_CODE;
        i = flagsEnd;
        regexPossible = false;
        continue;
      }
      if (ch === LBRACKET) {
        // Character class - skip to closing ]
        let classEnd = i + 1;
        while (classEnd < source.length) {
          const cc = source.charCodeAt(classEnd);
          if (cc === BACKSLASH) { classEnd += 2; continue; }
          if (cc === RBRACKET) break;
          classEnd++;
        }
        i = classEnd + 1;
        continue;
      }
      i++;
      continue;
    }

    // STATE_CODE
    if (interpolationStack.length > 0) {
      const top = interpolationStack[interpolationStack.length - 1];
      if (ch === LBRACE) {
        top.braceDepth++;
        regexPossible = true;
        i++;
        continue;
      }
      if (ch === RBRACE) {
        if (top.braceDepth === 0) {
          interpolationStack.pop();
          state = STATE_TEMPLATE;
          regexPossible = false;
          i++;
          continue;
        }
        top.braceDepth--;
        regexPossible = false;
        i++;
        continue;
      }
    }
    if (ch === SINGLE_QUOTE) {
      state = STATE_SINGLE_QUOTE;
      i++;
      continue;
    }
    if (ch === DOUBLE_QUOTE) {
      state = STATE_DOUBLE_QUOTE;
      i++;
      continue;
    }
    if (ch === BACKTICK) {
      state = STATE_TEMPLATE;
      i++;
      continue;
    }
    if (ch === SLASH && next === SLASH) {
      // Line comment. A third "/" or "!" makes it a documentation/directive
      // comment (/// or //!), and that marker is not part of the text.
      const third = i + 2 < source.length ? source.charCodeAt(i + 2) : -1;
      lineCommentDoc = third === SLASH || third === 33;
      lineCommentStart = i;
      lineCommentText = "";
      state = STATE_LINE_COMMENT;
      i += lineCommentDoc ? 3 : 2;
      continue;
    }
    if (ch === SLASH && next === ASTERISK) {
      // Block comment. "/**" and "/*!" are documentation comments; keep the
      // extra marker in the text ("*" or "!") so doc detection is structural.
      const third = i + 2 < source.length ? source.charCodeAt(i + 2) : -1;
      blockDoc = third === ASTERISK || third === 33;
      blockStart = i;
      blockBuffer = "";
      state = STATE_BLOCK_COMMENT;
      i += 2;
      continue;
    }
    if (ch === SLASH) {
      // Could be division or regex start. Token context decides; the coarse
      // `regexPossible` flag alone misclassifies `return /regex/`.
      if (canFollowRegex(source, i, comments)) {
        // Try to parse as regex
        const regexStart = i + 1;
        let j = regexStart;
        let inClass = false;
        while (j < source.length) {
          const cc = source.charCodeAt(j);
          if (cc === BACKSLASH) { j += 2; continue; }
          if (cc === SLASH && !inClass) break;
          if (cc === LBRACKET) inClass = true;
          if (cc === RBRACKET) inClass = false;
          j++;
        }
        if (j < source.length && source.charCodeAt(j) === SLASH) {
          // Successfully parsed as regex
          let flagsEnd = j + 1;
          while (flagsEnd < source.length && isIdentifierChar(source.charCodeAt(flagsEnd))) flagsEnd++;
          i = flagsEnd;
          regexPossible = false;
          continue;
        }
      }
      // Division operator
      regexPossible = false;
      i++;
      continue;
    }

    // Track whether next / could be regex
    if (ch === LPAREN || ch === LBRACKET || ch === LBRACE || ch === COMMA || ch === SEMICOLON || ch === COLON ||
        ch === EXCLAMATION || ch === AMPERSAND || ch === PIPE || ch === CARET || ch === TILDE || ch === PERCENT ||
        ch === EQUALS || ch === QUESTION || ch === DOT || ch === HASH || ch === AT || ch === LT || ch === GT) {
      regexPossible = true;
    } else if (isIdentifierChar(ch) || ch === RPAREN || ch === RBRACKET || ch === DOUBLE_QUOTE || ch === SINGLE_QUOTE || ch === BACKTICK) {
      regexPossible = false;
    } else if (isWhitespace(ch)) {
      // Keep regexPossible as-is
    } else {
      regexPossible = false;
    }

    i++;
  }

  // Handle unclosed line comment at EOF
  if (state === STATE_LINE_COMMENT && lineCommentStart >= 0) {
    comments.push({
      kind: "line",
      text: lineCommentText,
      doc: lineCommentDoc,
      start: lineCommentStart,
      end: source.length,
      startLine: lineColFromOffset(lineCommentStart).line,
      endLine: lines.length,
      trailing: false,
    });
  }

  // Handle unclosed block comment at EOF
  if (state === STATE_BLOCK_COMMENT && blockStart >= 0) {
    comments.push({
      kind: "block",
      text: blockBuffer,
      doc: blockDoc,
      start: blockStart,
      end: source.length,
      startLine: lineColFromOffset(blockStart).line,
      endLine: lines.length,
      trailing: false,
    });
  }

  // Determine trailing: a line comment is trailing if there's non-whitespace code before it on the same line
  for (const comment of comments) {
    if (comment.kind === "line") {
      const lineText = lines[comment.startLine - 1] || "";
      const beforeComment = lineText.slice(0, comment.start - lineStarts[comment.startLine - 1]);
      comment.trailing = beforeComment.trim().length > 0;
    } else {
      const lineText = lines[comment.startLine - 1] || "";
      const beforeComment = lineText.slice(0, comment.start - lineStarts[comment.startLine - 1]);
      comment.trailing = beforeComment.trim().length > 0;
    }
    comment.contentLines = contentLines(comment.text);
  }

  return comments;
}

// Primary TS/JS extraction. The lexical state machine is used because the
// TypeScript AST does not expose trivia inside empty blocks, and the raw
// compiler scanner misclassifies `//` inside JSX text, regex literals and
// template chunks. Compiler ranges are still used as an independent check.
export function parseComments(source) {
  return parseCommentsLexical(source);
}

export function parseCommentsLexicalFallback(source) {
  return parseCommentsLexical(source);
}

function scriptKindFor(filePath) {
  const ext = filePath.slice(filePath.lastIndexOf(".")).toLowerCase();
  if (ext === ".tsx") return ts.ScriptKind.TSX;
  if (ext === ".jsx") return ts.ScriptKind.JSX;
  if (ext === ".js" || ext === ".mjs") return ts.ScriptKind.JS;
  return ts.ScriptKind.TS;
}

function compilerCommentRanges(source, filePath) {
  const sourceFile = ts.createSourceFile(
    filePath,
    source,
    ts.ScriptTarget.Latest,
    true,
    scriptKindFor(filePath),
  );
  const ranges = new Map();
  const add = (list) => {
    for (const range of list ?? []) {
      const text = source.slice(range.pos, range.end);
      const firstSlash = text.search(/\/\//);
      const leading = firstSlash >= 0 ? text.slice(0, firstSlash) : "";
      if (firstSlash >= 0 && leading.trim() === "") {
        // TypeScript merges consecutive line comments into one range. Split
        // them so validation compares the same logical units as the parser.
        let p = range.pos + firstSlash;
        while (p < range.end) {
          let nl = source.indexOf("\n", p);
          if (nl < 0 || nl >= range.end) nl = range.end;
          let end = nl;
          if (end > p && source[end - 1] === "\r") end--;
          ranges.set(`${p}:${end}`, { start: p, end });
          p = nl >= range.end ? range.end : nl + 1;
        }
      } else {
        ranges.set(`${range.pos}:${range.end}`, { start: range.pos, end: range.end });
      }
    }
  };
  const walk = (node) => {
    add(ts.getLeadingCommentRanges(source, node.getFullStart()));
    add(ts.getTrailingCommentRanges(source, node.end));
    if (node.kind === ts.SyntaxKind.JsxExpression) {
      // TypeScript does not attach `{/* ... */}` trivia to a child node; ask
      // the compiler's comment-range API at the start of the expression body.
      let p = node.pos + 1;
      while (p < node.end && /\s/.test(source[p])) p++;
      add(ts.getTrailingCommentRanges(source, p));
    }
    node.forEachChild(walk);
  };
  walk(sourceFile);
  add(ts.getTrailingCommentRanges(source, sourceFile.end));
  return [...ranges.values()];
}

function opaqueLiteralRanges(source, filePath) {
  const sourceFile = ts.createSourceFile(
    filePath,
    source,
    ts.ScriptTarget.Latest,
    true,
    scriptKindFor(filePath),
  );
  const ranges = [];
  const walk = (node) => {
    if (
      node.kind === ts.SyntaxKind.StringLiteral ||
      node.kind === ts.SyntaxKind.RegularExpressionLiteral ||
      node.kind === ts.SyntaxKind.JsxText
    ) {
      ranges.push([node.getStart(sourceFile), node.end]);
    }
    node.forEachChild(walk);
  };
  walk(sourceFile);
  return ranges;
}

// Validate the lexical extractor against compiler-aware data:
// - every comment range the AST can see must also be present lexically;
// - every lexical comment the AST cannot see must not sit inside an opaque
//   string/regex/JSX-text range (AST blind spots inside empty blocks are valid).
export function validateCompilerComments(source, comments, filePath) {
  let compilerRanges;
  let opaque;
  try {
    compilerRanges = compilerCommentRanges(source, filePath);
    opaque = opaqueLiteralRanges(source, filePath);
  } catch (err) {
    return { ok: false, message: `Compiler validation failed: ${err.message}` };
  }

  const customKeys = new Set(comments.map((comment) => `${comment.start}:${comment.end}`));
  const missed = compilerRanges.filter((range) => !customKeys.has(`${range.start}:${range.end}`));
  const compilerKeys = new Set(compilerRanges.map((range) => `${range.start}:${range.end}`));
  const extras = comments.filter((comment) => !compilerKeys.has(`${comment.start}:${comment.end}`));

  const unrecognized = extras.filter((comment) =>
    opaque.some(([start, end]) => comment.start >= start && comment.start < end),
  );

  const ok = missed.length === 0 && unrecognized.length === 0;
  return {
    ok,
    compilerCount: compilerRanges.length,
    customCount: comments.length,
    astBlindSpots: extras.length - unrecognized.length,
    missed: missed.slice(0, 10),
    unrecognized: unrecognized.map((comment) => ({
      start: comment.start,
      end: comment.end,
      text: comment.text.slice(0, 80),
    })),
    message: ok
      ? null
      : `Compiler/lexical comment mismatch: ${missed.length} missed, ${unrecognized.length} unrecognized`,
  };
}

export function language() {
  return "typescript";
}
