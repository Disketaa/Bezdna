// Comment lint entry point.
// Preserves the original Cyrillic error message/exit behavior (C001) while
// also running the deterministic rule set C001-C007. Only errors make the
// process exit nonzero; warnings and informational findings are summarized.
//
// Usage:
//   node scripts/check-comments.mjs            # errors + summary
//   node scripts/check-comments.mjs --verbose  # every finding

import { relative } from "node:path";

import { scanFiles } from "./comments/scanner.mjs";
import { lintComments, formatFinding, hasErrors, summarizeFindings } from "./comments/rules.mjs";
import { applyProtection } from "./comments/protection.mjs";

const root = process.cwd();
const verbose = process.argv.slice(2).includes("--verbose");

const results = scanFiles();
const parserErrors = results.filter((result) => result.parserError);

for (const result of results) {
  if (result.parserError || result.comments.length === 0) continue;
  applyProtection(result.comments);
}

const allComments = [];
for (const result of results) {
  for (const comment of result.comments) allComments.push(comment);
}

const findings = lintComments(allComments);
const summary = summarizeFindings(findings);
const errors = findings.filter((finding) => finding.severity === "error");

for (const finding of errors) {
  // Keep the historical C001 line format for build-log compatibility.
  if (finding.ruleId === "C001") {
    console.error(
      `${relative(root, finding.file)}:${finding.line}: ${finding.message}`,
    );
  } else {
    console.error(
      `${relative(root, finding.file)}:${finding.line}:${finding.column} [${finding.ruleId}] ${finding.message}`,
    );
  }
}

if (verbose) {
  for (const finding of findings) {
    if (finding.severity === "error") continue;
    console.log(formatFinding({ ...finding, file: relative(root, finding.file) }));
  }
}

if (parserErrors.length > 0) {
  for (const result of parserErrors) {
    console.error(`${relative(root, result.file)}: parser failure: ${result.error}`);
  }
  console.error(`Comment check failed: ${parserErrors.length} file(s) could not be parsed`);
  process.exit(1);
}

if (hasErrors(findings)) {
  console.error(
    `Comment check failed (${errors.length} error(s), ${summary.bySeverity.warning} warning(s), ${summary.bySeverity.informational} informational)`,
  );
  process.exit(1);
}

if (verbose) {
  console.log(
    `Findings by rule: ${Object.entries(summary.byRule)
      .map(([rule, count]) => `${rule}=${count}`)
      .join(" ")}`,
  );
}

console.log(
  `Comment check passed (${allComments.length} comments across ${results.length} files; ` +
    `${summary.bySeverity.warning} warnings, ${summary.bySeverity.informational} informational)`,
);
