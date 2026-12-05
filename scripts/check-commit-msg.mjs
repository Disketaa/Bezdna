import { readFileSync } from "node:fs";

const file = process.argv[2];
if (!file) {
  console.error("Usage: node scripts/check-commit-msg.mjs <commit-msg-file>");
  process.exit(1);
}

const raw = readFileSync(file, "utf8");
const lines = raw.split(/\r?\n/).filter((line) => !line.startsWith("#"));

while (lines.length > 0 && lines[lines.length - 1].trim() === "") {
  lines.pop();
}

if (lines.length === 0 || lines[0].trim() === "") {
  console.error(
    'Commit rejected: commit message cannot be empty.\nHint: Provide a single-line plain subject (e.g. "Add queue collapse shortcut").',
  );
  process.exit(1);
}

if (lines.length > 1) {
  console.error(
    "Commit rejected: commit message must be a single line without a description/body.\nHint: Remove extra lines and keep only a concise one-line subject.",
  );
  process.exit(1);
}

const subject = lines[0].trim();
const conventionalRe =
  /^(feat|fix|chore|docs|style|refactor|perf|test|build|ci|revert)(\([^)]*\))?!?:\s*/i;
if (conventionalRe.test(subject)) {
  console.error(
    `Commit rejected: Conventional Commits prefixes like "${subject.split(":")[0]}:" are not allowed.\nHint: Use a plain one-line subject without prefixes (e.g. "Add queue collapse shortcut").`,
  );
  process.exit(1);
}
