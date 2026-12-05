// Lint rules for the Bezdna comment toolchain (C001-C007).
// Only errors (C001, C002 confirmed) cause a nonzero exit code.

import {
  CYRILLIC_RE,
  UNRESOLVED_RE,
  ENCODING_CORRUPTION_CONFIDENT,
  ENCODING_CORRUPTION_UNCERTAIN,
  DEFAULT_BUDGET,
  RULES,
  groupComments,
  DECORATIVE_RE,
  COMPACT_STYLE_RE,
} from "./config.mjs";
import {
  isSyntaxProtected,
  isSemanticProtected,
} from "./protection.mjs";

const CYRILLIC_GLOBAL_RE = new RegExp(CYRILLIC_RE.source, "g");

// Rule result shape:
// { ruleId, ruleName, severity, file, line, column, message, text }

function makeFinding(ruleId, severity, file, line, column, message, text) {
  return {
    ruleId,
    ruleName: RULES[ruleId]?.name ?? ruleId,
    severity,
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
  // Parser text starts after the opening delimiter ("//" or "/*").
  const delimiterWidth = 2;
  for (let li = 0; li < lines.length; li++) {
    const line = lines[li];
    CYRILLIC_GLOBAL_RE.lastIndex = 0;
    const match = CYRILLIC_GLOBAL_RE.exec(line);
    if (match === null) continue;
    const column =
      li === 0
        ? (comment.startColumn ?? 0) + delimiterWidth + match.index + 1
        : match.index + 1;
    // One error per comment line, matching the historical deduplicated output.
    findings.push(makeFinding(
      "C001", "error", comment.file, comment.startLine + li, column,
      "Cyrillic text in code comment — write comments in English",
      line.trim().slice(0, 90),
    ));
  }
  return findings;
}

// C002: encoding corruption — confirmed = error, uncertain = warning
function ruleC002(comment) {
  const findings = [];
  for (const pattern of ENCODING_CORRUPTION_CONFIDENT) {
    if (pattern.test(comment.text)) {
      findings.push(makeFinding(
        "C002", "error", comment.file, comment.startLine, 1,
        "Confirmed encoding corruption in comment",
        comment.text.trim().slice(0, 90),
      ));
      break; // one confirmed finding per comment
    }
  }
  if (findings.length === 0) {
    for (const pattern of ENCODING_CORRUPTION_UNCERTAIN) {
      if (pattern.test(comment.text)) {
        findings.push(makeFinding(
          "C002", "warning", comment.file, comment.startLine, 1,
          "Possible encoding corruption in comment",
          comment.text.trim().slice(0, 90),
        ));
        break;
      }
    }
  }
  return findings;
}

// C003: noncanonical comment shape — warning
// Block comments with delimiters on their own lines, or padded gutter lines.
function ruleC003(comment) {
  if (comment.kind !== "block" || isSyntaxProtected(comment)) return [];
  const findings = [];
  const lines = comment.text.split(/\r?\n/);
  // Parser text excludes the opening "/*" and closing "*/", so a leading or
  // trailing newline means a delimiter sits on its own line.
  if (/^\r?\n/.test(comment.text)) {
    findings.push(makeFinding(
      "C003", "warning", comment.file, comment.startLine, 1,
      "Noncanonical comment shape: opening delimiter on its own line",
      comment.text.trim().slice(0, 90),
    ));
  }
  if (/\r?\n[ \t]*$/.test(comment.text)) {
    findings.push(makeFinding(
      "C003", "warning", comment.file, comment.endLine, 1,
      "Noncanonical comment shape: closing delimiter on its own line",
      comment.text.trim().slice(0, 90),
    ));
  }
  // Check for padded gutter lines (blank lines with just *)
  for (let li = 1; li < lines.length - 1; li++) {
    if (/^\s*\*\s*$/.test(lines[li])) {
      findings.push(makeFinding(
        "C003", "warning", comment.file, comment.startLine + li, 1,
        "Noncanonical comment shape: padded gutter line",
        comment.text.trim().slice(0, 90),
      ));
      break;
    }
  }
  return findings;
}

// C004: trailing comments — warning
function ruleC004(comment) {
  if (!comment.trailing) return [];
  return [makeFinding(
    "C004", "warning", comment.file, comment.startLine, 1,
    "Trailing comment — shares its line with code in front of it",
    comment.text.trim().slice(0, 90),
  )];
}

// C005: logical comment block length budget — warning.
// Consecutive compatible line comments are one block. Meaningful contracts and
// other semantically protected blocks are excluded; documentation syntax alone
// is not an exemption, so verbose docs can still be flagged.
function ruleC005(block, budgetByLanguage) {
  if (block.comments.some((comment) => isSemanticProtected(comment))) return [];
  const budget = budgetByLanguage[block.language] ?? 3;
  if (block.contentLines <= budget) return [];
  const text = block.comments.map((comment) => comment.text.trim()).join(" ").trim();
  return [makeFinding(
    "C005", "warning", block.file, block.startLine, 1,
    `Comment block exceeds ${budget}-line budget (${block.contentLines} content lines, ${block.comments.length} comment(s))`,
    text.slice(0, 90),
  )];
}

// C006: split logical comment blocks — informational.
// Two line-comment blocks separated by exactly one blank line.
function ruleC006(block, nextBlock) {
  if (!nextBlock) return [];
  if (block.file !== nextBlock.file) return [];
  if (block.kind !== "line" || nextBlock.kind !== "line") return [];
  if (nextBlock.startLine !== block.endLine + 2) return [];
  const text = block.comments.map((comment) => comment.text.trim()).join(" ").trim();
  return [makeFinding(
    "C006", "informational", block.file, block.startLine, 1,
    `Split comment — only a blank line before next comment block on line ${nextBlock.startLine}`,
    text.slice(0, 90),
  )];
}

// C007: unresolved-work inventory — informational
function ruleC007(comment) {
  const findings = [];
  const lines = comment.text.split(/\r?\n/);
  for (let li = 0; li < lines.length; li++) {
    const line = lines[li];
    if (UNRESOLVED_RE.test(line)) {
      findings.push(makeFinding(
        "C007", "informational", comment.file, comment.startLine + li, 1,
        "TODO/FIXME/XXX in comment",
        line.trim().slice(0, 90),
      ));
    }
  }
  return findings;
}

// C008: decorative comments — warning.
// Detects separators, banners, dividers without informational content.
function ruleC008(comment) {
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
    findings.push(makeFinding(
      "C008", "warning", comment.file, comment.startLine, 1,
      "Decorative comment — separator or banner without informational content",
      comment.text.trim().slice(0, 90),
    ));
  }
  return findings;
}

// C009: noncanonical comment syntax — warning.
// Detects consecutive ordinary line comments and noncanonical documentation
// forms where compact conversion is supported.
function ruleC009(comment, block) {
  const findings = [];

  // Noncanonical block comment shape (delimiters on own lines, padded gutters)
  if (comment.kind === "block" && !isSyntaxProtected(comment)) {
    const lines = comment.text.split(/\r?\n/);
    let noncanonical = false;
    if (/^\r?\n/.test(comment.text)) noncanonical = true;
    if (/\r?\n[ \t]*$/.test(comment.text)) noncanonical = true;
    for (let li = 1; li < lines.length - 1; li++) {
      if (/^\s*\*\s*$/.test(lines[li])) { noncanonical = true; break; }
    }
    if (noncanonical) {
      findings.push(makeFinding(
        "C009", "warning", comment.file, comment.startLine, 1,
        "Noncanonical block comment shape — opening/closing delimiters should share lines with content",
        comment.text.trim().slice(0, 90),
      ));
    }
  }

  return findings;
}

// C009-block: consecutive ordinary line comments that could be one compact block
function ruleC009Block(block) {
  if (block.kind !== "line") return [];
  const findings = [];

  const allOrdinary = block.comments.every((c) => c.kind === "line" && !c.doc && !c.trailing);
  if (allOrdinary && block.comments.length > 1) {
    const text = block.comments.map((comment) => comment.text.trim()).join(" ");
    findings.push(makeFinding(
      "C009", "warning", block.file, block.startLine, 1,
      `Consecutive ordinary line comments — consider compact block comment (${block.comments.length} lines)`,
      text.slice(0, 90),
    ));
  }

  // Consecutive Rust outer doc /// lines that could be /** */ block doc
  const rustOuterDocs = block.comments.filter((c) => c.kind === "line" && c.text.startsWith("///") && !c.text.startsWith("///<"));
  if (rustOuterDocs.length > 1) {
    findings.push(makeFinding(
      "C009", "warning", block.file, block.startLine, 1,
      `Consecutive Rustdoc /// lines — consider compact /** */ block (${rustOuterDocs.length} lines)`,
      rustOuterDocs.map((c) => c.text.trim()).join(" ").slice(0, 90),
    ));
  }

  // Consecutive Rust inner doc //! lines that could be /*! */ block doc
  const rustInnerDocs = block.comments.filter((c) => c.kind === "line" && c.text.startsWith("//!"));
  if (rustInnerDocs.length > 1) {
    findings.push(makeFinding(
      "C009", "warning", block.file, block.startLine, 1,
      `Consecutive Rustdoc //! lines — consider compact /*! */ block (${rustInnerDocs.length} lines)`,
      rustInnerDocs.map((c) => c.text.trim()).join(" ").slice(0, 90),
    ));
  }

  return findings;
}

export function lintComments(comments, options = {}) {
  const { budgetByLanguage = DEFAULT_BUDGET } = options;
  const findings = [];
  const blocks = groupComments(comments);

  for (const comment of comments) {
    findings.push(...ruleC001(comment));
    findings.push(...ruleC002(comment));
    findings.push(...ruleC003(comment));
    findings.push(...ruleC004(comment));
    findings.push(...ruleC007(comment));
    findings.push(...ruleC008(comment));
    findings.push(...ruleC009(comment, null));
  }

  for (let i = 0; i < blocks.length; i++) {
    const block = blocks[i];
    const nextBlock = i + 1 < blocks.length ? blocks[i + 1] : null;
    findings.push(...ruleC005(block, budgetByLanguage));
    findings.push(...ruleC006(block, nextBlock));
    findings.push(...ruleC009Block(block));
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
