// Comment audit CLI for the Bezdna comment toolchain.
// Read-only semantic heuristics — does not modify any source files.
// Usage:
//   node scripts/audit-comments.mjs           # text report
//   node scripts/audit-comments.mjs --json    # JSON report

import { scanFiles } from "./comments/scanner.mjs";
import { applyProtection } from "./comments/protection.mjs";
import { auditComments, summarizeAudit, formatFinding, formatJSON } from "./comments/audit.mjs";

const args = process.argv.slice(2);
const json = args.includes("--json");

const results = scanFiles();

// Apply protection
for (const result of results) {
  if (result.parserError || result.comments.length === 0) continue;
  applyProtection(result.comments);
}

const allComments = [];
for (const result of results) {
  for (const c of result.comments) {
    allComments.push(c);
  }
}

// Build code context: following code for each file (simplified — uses file source)
import { readFileSync } from "node:fs";
const codeContext = {};
for (const result of results) {
  if (result.parserError) continue;
  try {
    codeContext[result.file] = readFileSync(result.file, "utf8");
  } catch {
    codeContext[result.file] = "";
  }
}

const findings = auditComments(allComments, codeContext);
const summary = summarizeAudit(findings);

if (json) {
  const report = {
    summary,
    filesScanned: results.length,
    parserErrors: results.filter((r) => r.parserError).length,
    findings,
  };
  console.log(formatJSON(report));
} else {
  console.log(`Comment Audit — ${summary.total} findings across ${results.length} files`);
  console.log(`Categories: ${JSON.stringify(summary.byCategory)}`);
  console.log(`Severity: ${JSON.stringify(summary.bySeverity)}\n`);

  const byCategory = {};
  for (const f of findings) {
    if (!byCategory[f.category]) byCategory[f.category] = [];
    byCategory[f.category].push(f);
  }

  const order = ["redundant", "scaffolding", "stale", "verbose", "unresolved"];
  for (const cat of order) {
    const group = byCategory[cat];
    if (!group || group.length === 0) continue;
    console.log(`${cat.toUpperCase()} (${group.length})`);
    for (const f of group) {
      console.log(`  ${formatFinding(f)}`);
    }
    console.log("");
  }

  if (summary.total === 0) {
    console.log("No audit findings.");
  }
}
