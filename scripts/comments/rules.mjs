import {
  CYRILLIC_RE,
  UNRESOLVED_RE,
  ENCODING_CORRUPTION_CONFIDENT,
  ENCODING_CORRUPTION_UNCERTAIN,
  DEFAULT_BUDGET,
  RULES,
  COMMENT_STYLE,
  C_STYLE_LANGUAGES,
  buildLineIndex,
  isPlainCommentProse,
  rustdocLineMarker,
  simpleRustdocLine,
  groupComments,
  DECORATIVE_RE,
} from "./config.mjs";
import { isSyntaxProtected, isSemanticProtected } from "./protection.mjs";

const CYRILLIC_GLOBAL_RE = new RegExp(CYRILLIC_RE.source, "g");

function makeFinding(ruleId, severity, file, line, column, message, text) {
  return {
    ruleId,
    ruleName: RULES[ruleId]?.name ?? ruleId,
    severity: severity ?? RULES[ruleId].severity,
    file,
    line,
    column: column ?? 1,
    message,
    text: text ?? "",
  };
}

// C001: Cyrillic in comments — error
function ruleC001(comment) {
  const findings = [];
  const lines = comment.text.split(/\r?\n/);
  const delimiterWidth = 2;
  for (let li = 0; li < lines.length; li++) {
    const line = lines[li];
    CYRILLIC_GLOBAL_RE.lastIndex = 0;
    const match = CYRILLIC_GLOBAL_RE.exec(line);
    if (match === null) continue;
    const column =
      li === 0 ? (comment.startColumn ?? 0) + delimiterWidth + match.index + 1 : match.index + 1;
    findings.push(
      makeFinding(
        "C001",
        "error",
        comment.file,
        comment.startLine + li,
        column,
        "Cyrillic text in code comment — write comments in English",
        line.trim().slice(0, 90),
      ),
    );
  }
  return findings;
}

function ruleC002(comment) {
  const findings = [];
  for (const pattern of ENCODING_CORRUPTION_CONFIDENT) {
    if (pattern.test(comment.text)) {
      findings.push(
        makeFinding(
          "C002",
          "error",
          comment.file,
          comment.startLine,
          1,
          "Confirmed encoding corruption in comment",
          comment.text.trim().slice(0, 90),
        ),
      );
      break;
    }
  }
  if (findings.length === 0) {
    for (const pattern of ENCODING_CORRUPTION_UNCERTAIN) {
      if (pattern.test(comment.text)) {
        findings.push(
          makeFinding(
            "C002",
            "warning",
            comment.file,
            comment.startLine,
            1,
            "Possible encoding corruption in comment",
            comment.text.trim().slice(0, 90),
          ),
        );
        break;
      }
    }
  }
  return findings;
}

function nativeSyntaxReason(comment) {
  return comment.protectionReasons?.find(
    (reason) => reason === "directive" || reason === "license",
  );
}

function ruleC003(comment) {
  if (
    !C_STYLE_LANGUAGES.has(comment.language) ||
    comment.kind !== "block" ||
    comment.doc ||
    nativeSyntaxReason(comment)
  )
    return [];
  const findings = [];
  const lines = comment.text.split(/\r?\n/);
  if (/^\r?\n/.test(comment.text)) {
    findings.push(
      makeFinding(
        "C003",
        undefined,
        comment.file,
        comment.startLine,
        1,
        "Noncanonical comment shape: opening delimiter on its own line",
        comment.text.trim().slice(0, 90),
      ),
    );
  }
  if (/\r?\n[ \t]*$/.test(comment.text)) {
    findings.push(
      makeFinding(
        "C003",
        undefined,
        comment.file,
        comment.endLine,
        1,
        "Noncanonical comment shape: closing delimiter on its own line",
        comment.text.trim().slice(0, 90),
      ),
    );
  }
  for (let li = 1; li < lines.length - 1; li++) {
    if (/^\s*\*\s*$/.test(lines[li])) {
      findings.push(
        makeFinding(
          "C003",
          undefined,
          comment.file,
          comment.startLine + li,
          1,
          "Noncanonical comment shape: padded gutter line",
          comment.text.trim().slice(0, 90),
        ),
      );
      break;
    }
  }
  return findings;
}

function ruleC004(comment) {
  if (!comment.trailing || nativeSyntaxReason(comment)) return [];
  return [
    makeFinding(
      "C004",
      undefined,
      comment.file,
      comment.startLine,
      (comment.startColumn ?? 0) + 1,
      "Trailing comment — shares its line with code in front of it",
      comment.text.trim().slice(0, 90),
    ),
  ];
}

function ruleC005(block, budgetByLanguage, source) {
  if (block.comments.some((comment) => isSemanticProtected(comment))) return [];
  const isHeader = source !== undefined && !source.slice(0, block.start).trim();
  const budget = isHeader ? COMMENT_STYLE.headerMaxLines : (budgetByLanguage[block.language] ?? 3);
  if (block.contentLines <= budget) return [];
  const text = block.comments
    .map((comment) => comment.text.trim())
    .join(" ")
    .trim();
  return [
    makeFinding(
      "C005",
      undefined,
      block.file,
      block.startLine,
      1,
      `${isHeader ? "File header" : "Comment block"} exceeds ${budget}-line budget (${block.contentLines} content lines, ${block.comments.length} comment(s))`,
      text.slice(0, 90),
    ),
  ];
}

/* C006: split logical comment blocks — error.
Two line-comment blocks separated by exactly one blank line. */
function ruleC006(block, nextBlock, source) {
  if (!nextBlock) return [];
  if (block.file !== nextBlock.file) return [];
  if (block.kind !== "line" || nextBlock.kind !== "line") return [];
  if (block.doc || nextBlock.doc || block.trailing || nextBlock.trailing) return [];
  if (block.comments.some(nativeSyntaxReason) || nextBlock.comments.some(nativeSyntaxReason))
    return [];
  if (nextBlock.startLine !== block.endLine + 2) return [];
  if (source === undefined || /\S/.test(source.slice(block.end, nextBlock.start))) return [];
  if (block.comments[0].startColumn !== nextBlock.comments[0].startColumn) return [];
  const text = block.comments
    .map((comment) => comment.text.trim())
    .join(" ")
    .trim();
  return [
    makeFinding(
      "C006",
      undefined,
      block.file,
      block.startLine,
      1,
      `Split comment — only a blank line before next comment block on line ${nextBlock.startLine}`,
      text.slice(0, 90),
    ),
  ];
}

function ruleC007(comment) {
  const findings = [];
  const lines = comment.text.split(/\r?\n/);
  for (let li = 0; li < lines.length; li++) {
    const line = lines[li];
    if (UNRESOLVED_RE.test(line)) {
      findings.push(
        makeFinding(
          "C007",
          "informational",
          comment.file,
          comment.startLine + li,
          1,
          "TODO/FIXME/XXX in comment",
          line.trim().slice(0, 90),
        ),
      );
    }
  }
  return findings;
}

function ruleC008(comment) {
  if (comment.doc || nativeSyntaxReason(comment)) return [];
  const findings = [];
  const lines = comment.text.split(/\r?\n/);
  let decorativeLineCount = 0;
  let nonEmptyLineCount = 0;
  for (let li = 0; li < lines.length; li++) {
    const line = lines[li].trim();
    if (line === "") continue;
    nonEmptyLineCount++;
    for (const pattern of DECORATIVE_RE) {
      if (pattern.test(line)) {
        decorativeLineCount++;
        break;
      }
    }
  }
  if (nonEmptyLineCount > 0 && decorativeLineCount === nonEmptyLineCount) {
    findings.push(
      makeFinding(
        "C008",
        undefined,
        comment.file,
        comment.startLine,
        1,
        "Decorative comment — separator or banner without informational content",
        comment.text.trim().slice(0, 90),
      ),
    );
  }
  return findings;
}

function ruleC009Block(block, source) {
  if (
    !C_STYLE_LANGUAGES.has(block.language) ||
    block.kind !== "line" ||
    block.trailing ||
    block.comments.length < 2 ||
    block.comments.some(nativeSyntaxReason)
  )
    return [];
  const first = block.comments[0];
  if (block.doc) {
    const marker = block.language === "rust" && rustdocLineMarker(source, first);
    if (
      !marker ||
      !block.comments.every(
        (c) => rustdocLineMarker(source, c) === marker && simpleRustdocLine(c.text),
      )
    )
      return [];
  }
  return [
    makeFinding(
      "C009",
      undefined,
      block.file,
      block.startLine,
      (first.startColumn ?? 0) + 1,
      `Use a compact block for these ${block.doc ? "Rustdoc" : "consecutive comment"} lines`,
      first.text.trim(),
    ),
  ];
}

function ruleC010(comment, index) {
  if (!index || nativeSyntaxReason(comment)) return [];
  const findings = [];
  const { printWidth } = COMMENT_STYLE;
  const lines = comment.text.split(/\r\n|\r|\n/);
  for (let i = 0; i < lines.length; i++) {
    const number = comment.startLine + i;
    const width =
      (number === comment.endLine ? comment.end : index.lineEnds[number - 1]) -
      index.lineStarts[number - 1];
    if (width <= printWidth) continue;
    const text = lines[i].trim();
    const prose =
      !comment.doc &&
      isPlainCommentProse(text) &&
      text.split(" ").every((word) => word.length <= printWidth - 3);
    findings.push(
      makeFinding(
        "C010",
        prose ? undefined : "warning",
        comment.file,
        number,
        printWidth + 1,
        `Comment line is ${width} columns (limit ${printWidth})${prose ? "" : "; non-prose or documentation, review manually"}`,
        text.slice(0, 90),
      ),
    );
  }
  return findings;
}

export function lintComments(comments, options = {}) {
  const { budgetByLanguage = DEFAULT_BUDGET, source } = options;
  const index = source === undefined ? null : buildLineIndex(source);
  const findings = [];
  const blocks = groupComments(comments);

  for (const comment of comments) {
    findings.push(...ruleC001(comment));
    findings.push(...ruleC002(comment));
    findings.push(...ruleC003(comment));
    findings.push(...ruleC004(comment));
    findings.push(...ruleC007(comment));
    findings.push(...ruleC008(comment));
    findings.push(...ruleC010(comment, index));
  }

  for (let i = 0; i < blocks.length; i++) {
    const block = blocks[i];
    const nextBlock = i + 1 < blocks.length ? blocks[i + 1] : null;
    findings.push(...ruleC005(block, budgetByLanguage, source));
    findings.push(...ruleC006(block, nextBlock, source));
    findings.push(...ruleC009Block(block, source));
  }

  return findings;
}

export function summarizeFindings(findings) {
  const byRule = {};
  const bySeverity = { error: 0, warning: 0, informational: 0 };
  for (const f of findings) {
    if (!byRule[f.ruleId]) byRule[f.ruleId] = 0;
    byRule[f.ruleId]++;
    bySeverity[f.severity]++;
  }
  return { total: findings.length, byRule, bySeverity };
}

export function hasErrors(findings) {
  return findings.some((f) => f.severity === "error");
}

export function formatFinding(finding) {
  return `${finding.file}:${finding.line}:${finding.column} [${finding.ruleId}] ${finding.message}`;
}
