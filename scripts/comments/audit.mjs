// Comment audit tool for the Bezdna comment toolchain.
// Read-only semantic heuristics:
// - Redundant code narration
// - Comment/code lexical overlap
// - Scaffolding and temporary implementation narration
// - Suspicious stale references
// - Excessively verbose comments
// - Unresolved work items
//
// Lexical overlap is a review signal, not proof of redundancy.
// TODOs, questions, hedging are NOT classified as confirmed stale.
// Numeric ranges, units, formulas, behavioral contracts are NOT
// automatically classified as redundant.

import {
  UNRESOLVED_RE,
  overlapScore,
  contentLines,
  OVERLAP_HIGH,
  OVERLAP_MEDIUM,
} from "./config.mjs";
import { isSemanticProtected } from "./protection.mjs";
const QUESTION_RE = /\?\s*$/;
const HEDGE_RE = /\b(not sure|no idea|might need|maybe we|could add|probably should|ignore or wait|for now,? assume|temporary|hack|quick.?fix)/i;
const SCFOLD_RE = /\b(we.?ll|we will|will add|will define|placeholder|stub|mock)\b/i;
const STALE_RE = /\b(obsolete|deprecated|removed|no longer|used to|previously|old version)\b/i;
const NUMERIC_RE = /\b\d+(\.\d+)?\s*(px|rem|em|ms|sec|secs|seconds|minutes|hours|days|bytes|KB|MB|GB|%|LUFS|dBTP|dB)\b/;
const FORMULA_RE = /[\(\)\*\/\+\-]=?\s*\d|\b(log|sin|cos|tan|pow|sqrt|exp|min|max|abs|round|floor|ceil)\b/i;
const CONTRACT_RE = /\b(must|shall|never|always|invariant|precondition|postcondition|guarantee|contract)\b/i;

// Audit finding shape:
// { category, severity, file, line, column, message, text, overlap, matching, confidence }

function makeFinding(category, severity, file, line, column, message, text, overlap, matching, confidence) {
  return {
    category,
    severity,
    file,
    line,
    column: column ?? 1,
    message,
    text: text ?? "",
    overlap: overlap ?? 0,
    matching: matching ?? [],
    confidence: confidence ?? "low",
  };
}

// Check if text contains numeric ranges, units, or formulas (should not be auto-redundant)
function hasDomainConstants(text) {
  return NUMERIC_RE.test(text) || FORMULA_RE.test(text) || CONTRACT_RE.test(text);
}

// Check if text looks like scaffolding/temporary narration
function isScaffolding(text) {
  return SCFOLD_RE.test(text);
}

// Check if text contains unresolved work items
function hasUnresolved(text) {
  return UNRESOLVED_RE.test(text);
}

// Check if text contains questions or hedging (NOT stale)
function hasQuestionOrHedge(text) {
  return QUESTION_RE.test(text) || HEDGE_RE.test(text);
}

// Compute lexical overlap between comment and following code
function computeOverlap(commentText, codeText) {
  return overlapScore(commentText, codeText);
}

// Audit a single comment against its following code
function auditComment(comment, followingCode) {
  const findings = [];

  // Documentation syntax alone is not semantically protected: redundant docs
  // should still be reported. Only meaningful contracts/workarounds/etc skip.
  if (isSemanticProtected(comment)) {
    // Still report unresolved items even in protected comments
    if (hasUnresolved(comment.text)) {
      findings.push(makeFinding(
        "unresolved", "informational", comment.file, comment.startLine, 1,
        "Unresolved work item in protected comment",
        comment.text.trim().slice(0, 120),
        0, [], "high",
      ));
    }
    return findings;
  }

  const commentText = comment.text;
  const codeText = followingCode ?? "";

  // 1. Redundant code narration via lexical overlap
  const overlap = computeOverlap(commentText, codeText);
  const isHighOverlap = overlap.score >= OVERLAP_HIGH;
  const isMediumOverlap = overlap.score >= OVERLAP_MEDIUM && overlap.score < OVERLAP_HIGH;
  const hasDomain = hasDomainConstants(commentText);

  if (isHighOverlap && !hasDomain) {
    // High overlap + no domain constants = likely redundant
    findings.push(makeFinding(
      "redundant", "warning", comment.file, comment.startLine, 1,
      `Comment likely restates code (overlap ${(overlap.score * 100).toFixed(0)}%)`,
      commentText.trim().slice(0, 120),
      overlap.score, overlap.matching, "medium",
    ));
  } else if (isMediumOverlap && !hasDomain) {
    // Medium overlap = review signal
    findings.push(makeFinding(
      "redundant", "informational", comment.file, comment.startLine, 1,
      `Comment may restate code (overlap ${(overlap.score * 100).toFixed(0)}%) — review`,
      commentText.trim().slice(0, 120),
      overlap.score, overlap.matching, "low",
    ));
  }

  // 2. Scaffolding / temporary implementation narration
  if (isScaffolding(commentText)) {
    findings.push(makeFinding(
      "scaffolding", "informational", comment.file, comment.startLine, 1,
      "Scaffolding or temporary implementation narration",
      commentText.trim().slice(0, 120),
      overlap.score, overlap.matching, "medium",
    ));
  }

  // 3. Suspicious stale references (NOT questions/hedging)
  if (STALE_RE.test(commentText) && !hasQuestionOrHedge(commentText)) {
    findings.push(makeFinding(
      "stale", "informational", comment.file, comment.startLine, 1,
      "Possible stale reference — verify against current implementation",
      commentText.trim().slice(0, 120),
      overlap.score, overlap.matching, "low",
    ));
  }

  // 4. Excessively verbose comments
  const cLines = contentLines(commentText);
  const budget = comment.language === "css" ? 6 : 3;
  if (cLines > budget) {
    findings.push(makeFinding(
      "verbose", "informational", comment.file, comment.startLine, 1,
      `Comment exceeds ${budget}-line budget (${cLines} content lines)`,
      commentText.trim().slice(0, 120),
      overlap.score, overlap.matching, "low",
    ));
  }

  // 5. Unresolved work items (TODO/FIXME/XXX)
  if (hasUnresolved(commentText)) {
    findings.push(makeFinding(
      "unresolved", "informational", comment.file, comment.startLine, 1,
      "Unresolved work item (TODO/FIXME/XXX)",
      commentText.trim().slice(0, 120),
      overlap.score, overlap.matching, "high",
    ));
  }

  return findings;
}

// Build per-file sorted comment lists so each comment is compared only with the
// code that follows it, never with its own text or unrelated later comments.
function followingCodeFor(comment, source, commentsInFile) {
  if (!source) return "";
  const start = comment.end ?? comment.start ?? 0;
  let end = Math.min(source.length, start + 800);
  for (const other of commentsInFile) {
    if (other.start > start) {
      end = Math.min(end, other.start);
      break;
    }
  }
  return source.slice(start, end);
}

export function auditComments(comments, codeContext = {}) {
  const findings = [];
  const byFile = new Map();
  for (const comment of comments) {
    if (!byFile.has(comment.file)) byFile.set(comment.file, []);
    byFile.get(comment.file).push(comment);
  }
  for (const list of byFile.values()) {
    list.sort((a, b) => (a.start ?? 0) - (b.start ?? 0));
  }

  for (const comment of comments) {
    const source = codeContext[comment.file] ?? "";
    const followingCode = followingCodeFor(comment, source, byFile.get(comment.file) ?? []);
    findings.push(...auditComment(comment, followingCode));
  }

  // Sort deterministically by file, line, category, then text.
  findings.sort((a, b) => {
    if (a.file !== b.file) return a.file.localeCompare(b.file);
    if (a.line !== b.line) return a.line - b.line;
    if (a.category !== b.category) return a.category.localeCompare(b.category);
    return a.text.localeCompare(b.text);
  });

  return findings;
}

export function summarizeAudit(findings) {
  const byCategory = {};
  const bySeverity = { error: 0, warning: 0, informational: 0 };
  for (const f of findings) {
    if (!byCategory[f.category]) byCategory[f.category] = 0;
    byCategory[f.category]++;
    bySeverity[f.severity]++;
  }
  return { total: findings.length, byCategory, bySeverity };
}

export function formatFinding(finding) {
  const overlapInfo = finding.matching && finding.matching.length > 0
    ? ` (overlap=${(finding.overlap * 100).toFixed(0)}%, match=${finding.matching.slice(0, 5).join(", ")})`
    : "";
  return `${finding.file}:${finding.line} [${finding.category}] ${finding.message}${overlapInfo}`;
}

export function formatJSON(findings) {
  return JSON.stringify(findings, null, 2);
}
