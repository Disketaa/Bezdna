import { readdirSync, readFileSync } from "node:fs";
import { join, relative } from "node:path";

const root = process.cwd();
const srcDir = join(root, "src");
const files = [];

function walk(dir) {
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const full = join(dir, entry.name);
    if (entry.isDirectory()) {
      walk(full);
    } else if (entry.name.endsWith(".css") && entry.name !== "tokens.css") {
      files.push(full);
    }
  }
}

walk(srcDir);

const hex = /#[0-9a-fA-F]{3,8}\b/;
const px = /\b\d+(?:\.\d+)?px\b/;
const rem = /\b\d+(?:\.\d+)?rem\b/;
const paletteFiles = new Set(["colors.css", "tokens.css"]);
const errors = [];

for (const file of files) {
  const css = readFileSync(file, "utf8").replace(/\/\*[\s\S]*?\*\//g, "");
  const rel = relative(root, file);
  const paletteFile = paletteFiles.has(file.split(/[\\/]/).pop());
  css.split(/\r?\n/).forEach((line, index) => {
    if (!paletteFile && hex.test(line)) {
      errors.push(`${rel}:${index + 1}: hardcoded color — use var(--color-*)`);
    }
    if (px.test(line)) {
      errors.push(
        `${rel}:${index + 1}: hardcoded px — use var(--space-*|--radius-*|--font-size-*|--border-width)`,
      );
    }
    if (rem.test(line)) {
      errors.push(`${rel}:${index + 1}: hardcoded rem — use tokens`);
    }
  });
}

if (errors.length > 0) {
  console.error(`Token check failed (${errors.length}):\n${errors.join("\n")}`);
  process.exit(1);
}

console.log(`Token check passed (${files.length} files)`);
