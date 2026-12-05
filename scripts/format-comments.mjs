// Comment formatter CLI for the Bezdna comment toolchain.
// Usage:
//   node scripts/format-comments.mjs --check    # check-only (default)
//   node scripts/format-comments.mjs --write    # apply formatting

import { scanFiles } from "./comments/scanner.mjs";
import { applyProtection } from "./comments/protection.mjs";
import { formatResults } from "./comments/formatter.mjs";

const args = process.argv.slice(2);
const write = args.includes("--write");
const check = args.includes("--check");

// Default to check-only behavior
const shouldWrite = write && !check;

const results = scanFiles();

// Apply protection
for (const result of results) {
  if (result.parserError || result.comments.length === 0) continue;
  applyProtection(result.comments);
}

const formatted = formatResults(results, shouldWrite);

console.log(`Comment formatter: ${formatted.totalChanged} comments need reshaping across ${results.length} files.`);
if (formatted.totalSkipped > 0) {
  console.log(`Comment formatter: ${formatted.totalSkipped} transformations skipped (see details below).`);
}

let failed = false;
for (const fr of formatted.fileResults) {
  if (fr.error) {
    console.error(`  ERROR: ${fr.file}: ${fr.error}`);
    failed = true;
    continue;
  }
  if (fr.changed > 0) {
    const action = shouldWrite ? "rewrote" : "needs reshaping";
    console.log(`  ${action}: ${fr.file} (${fr.changed} comments)`);
  }
  if (fr.skipped && fr.skipped.length > 0) {
    for (const s of fr.skipped) {
      console.log(`  SKIPPED: ${fr.file}:${s.line} [${s.type}] ${s.reason}`);
    }
  }
}

if (failed) {
  console.error("\nFormatting failed because one or more files could not be processed.");
  process.exit(1);
}

if (!shouldWrite && formatted.totalChanged > 0) {
  console.error("\nFormatting check failed. Run 'node scripts/format-comments.mjs --write' to apply.");
  process.exit(1);
}

if (shouldWrite) {
  console.log("\nFormatted comments applied.");
}
