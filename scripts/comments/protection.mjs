// Protection logic for the Bezdna comment toolchain.
// Determines which comments are protected from linting and formatting.
// Protection does NOT depend exclusively on explicit uppercase markers.

import { PROTECT_PATTERNS } from "./config.mjs";

// Protection categories:
// - doc: Rustdoc (///, //!, /** */) and JSDoc (/** */)
// - license: License and copyright headers
// - directive: Compiler, linter, formatter directives
// - safety: SAFETY and lock-order explanations
// - invariant: Invariants, transaction boundaries, cancellation contracts
// - api: Public API guarantees
// - domain: Mathematical formulas, units, domain constants
// - workaround: Compatibility and provider workarounds
// - example: Examples, code fences, documentation links

// Structural markers identify documentation comments from parser text, where
// the opening delimiter has already been consumed:
//   block "/** ... */" -> text starts with "*"
//   line  "/// ..."    -> text starts with "/"
//   line  "//! ..."    -> text starts with "!"
const DOC_BLOCK_RE = /^\*/;
const DOC_LINE_RE = /^\s*[/!]/;
const DIRECTIVE_RE =
  /(@ts-(?:ignore|expect-error|nocheck)|eslint[- ]|stylelint[- ]|prettier-ignore|ts-ignore|ts-expect-error|clippy::|rustfmt::|noinspection)/i;
const LICENSE_RE = /(copyright|licen[cs]e|spdx|permission is hereby granted)/i;
const SAFETY_RE = /(safety|lock[ -]order|deadlock|must[ -]never|never[ -]block)/i;
const INVARIANT_RE =
  /(invariant|transaction|atomic(?:ally)?|cancellation|cancel(?:led|lation)?|rollback|precondition|postcondition|must not|must never|must be)/i;
const API_RE =
  /(public api|api guarantee|stable api|breaking change|backwards? compat|callers? (?:can|must|should)|export(?:ed)? (?:function|class|interface|type)|pub (?:fn|struct|enum|trait))/i;
const CONTRACT_RE =
  /(guarantee|contract|must (?:be|remain|stay|hold)|always (?:be|return)|never (?:be|return|reorder|drop)|thread[- ]safe|re-?entrant|ordering|serializ)/i;
const DOMAIN_RE =
  /(log10\(|LUFS|dBTP|true[ .-]?peak|headroom|10\^\(gain_db|formula|coefficient|frequency|sample rate|nyquist|hz\b|khz\b|ms\b)/i;
const WORKAROUND_RE = /(workaround|fallback|compatibility|provider|quirk|due to .* bug)/i;
const EXAMPLE_RE = /(```|~~~|https?:\/\/|@example|for example|e\.g\.)/i;

// `syntax` means the formatter must not alter the comment. `semantic` means the
// contents are meaningful enough that audit redundancy rules should skip them.
// Documentation syntax is protected but is NOT automatically semantically
// useful: redundant docs may still be reported for review.
export const PROTECTION_CATEGORIES = [
  {
    name: "doc",
    // Block documentation (/** */, /*! */) is syntax-protected. Line
    // documentation (///, //!) is NOT syntax-protected so it can be
    // converted to block form by the formatter.
    syntax: (comment) => comment?.kind === "block",
    semantic: false,
    test: (text, comment) => {
      if (comment?.doc === true) return true;
      if (comment?.kind === "block") return DOC_BLOCK_RE.test(text);
      if (comment?.kind === "line") return DOC_LINE_RE.test(text);
      return /^\s*(\/\*\*|\/\/\/|\/\/!)/.test(text);
    },
  },
  { name: "license", syntax: true, semantic: true, test: (text) => LICENSE_RE.test(text) },
  { name: "directive", syntax: true, semantic: false, test: (text) => DIRECTIVE_RE.test(text) },
  { name: "safety", syntax: false, semantic: true, test: (text) => SAFETY_RE.test(text) },
  { name: "invariant", syntax: false, semantic: true, test: (text) => INVARIANT_RE.test(text) },
  { name: "api", syntax: false, semantic: true, test: (text) => API_RE.test(text) },
  { name: "contract", syntax: false, semantic: true, test: (text) => CONTRACT_RE.test(text) },
  { name: "domain", syntax: true, semantic: true, test: (text) => DOMAIN_RE.test(text) },
  { name: "workaround", syntax: false, semantic: true, test: (text) => WORKAROUND_RE.test(text) },
  { name: "example", syntax: true, semantic: true, test: (text) => EXAMPLE_RE.test(text) },
];

// Additional config-based patterns preserve legacy protection and are treated
// as both syntax- and semantics-relevant.
const CONFIG_PROTECT_RE = new RegExp(PROTECT_PATTERNS.map((p) => p.source).join("|"), "i");

export function isProtectedComment(text, comment) {
  const reasons = [];
  const syntaxReasons = [];
  const semanticReasons = [];
  for (const { name, syntax, semantic, test } of PROTECTION_CATEGORIES) {
    if (!test(text, comment)) continue;
    reasons.push(name);
    const syntaxFlag = typeof syntax === "function" ? syntax(comment) : !!syntax;
    const semanticFlag = typeof semantic === "function" ? semantic(comment) : !!semantic;
    if (syntaxFlag) syntaxReasons.push(name);
    if (semanticFlag) semanticReasons.push(name);
  }
  if (CONFIG_PROTECT_RE.test(text)) {
    reasons.push("config");
    syntaxReasons.push("config");
    semanticReasons.push("config");
  }
  return {
    protected: reasons.length > 0,
    syntaxProtected: syntaxReasons.length > 0,
    semanticProtected: semanticReasons.length > 0,
    reasons,
    syntaxReasons,
    semanticReasons,
  };
}

export function applyProtection(comments) {
  for (const comment of comments) {
    const result = isProtectedComment(comment.text, comment);
    comment.protected = result.protected;
    comment.syntaxProtected = result.syntaxProtected;
    comment.semanticProtected = result.semanticProtected;
    comment.protectionReasons = result.reasons;
    comment.semanticReasons = result.semanticReasons;
  }
  return comments;
}

export function isProtected(comment) {
  return comment.protected === true;
}

export function isSyntaxProtected(comment) {
  if (comment.syntaxProtected === true) return true;
  if (comment.syntaxProtected === false) return false;
  return comment.protected === true; // legacy/manual callers
}

export function isSemanticProtected(comment) {
  if (comment.semanticProtected === true) return true;
  if (comment.semanticProtected === false) return false;
  return comment.protected === true; // legacy/manual callers
}
