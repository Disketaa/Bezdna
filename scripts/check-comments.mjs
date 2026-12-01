import { readdirSync, readFileSync } from "node:fs";
import { join, relative } from "node:path";

const root = process.cwd();
const targets = [join(root, "src"), join(root, "src-tauri", "src"), join(root, "scripts")];
const ignoredFiles = new Set([join(root, "src", "assets", "translations.ts")]);
const exts = new Set([".ts", ".css", ".rs", ".mjs"]);
const cyrillicRe = /[а-яА-ЯёЁ]/;

function walk(dir, out = []) {
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const full = join(dir, entry.name);
    if (entry.isDirectory()) {
      walk(full, out);
    } else if (!ignoredFiles.has(full)) {
      const dot = entry.name.lastIndexOf(".");
      if (dot >= 0 && exts.has(entry.name.slice(dot))) {
        out.push(full);
      }
    }
  }
  return out;
}

function findCyrillicComments(source, isCss) {
  const hits = [];
  let line = 1;
  let i = 0;
  let state = "code"; // code | sq | dq | bt | line | block

  while (i < source.length) {
    const ch = source[i];
    const next = source[i + 1];

    if (ch === "\n") {
      if (state === "line") state = "code";
      line += 1;
      i += 1;
      continue;
    }

    if (state === "code") {
      if (ch === "'") {
        state = "sq";
      } else if (ch === '"') {
        state = "dq";
      } else if (!isCss && ch === "`") {
        state = "bt";
      } else if (!isCss && ch === "/" && next === "/") {
        state = "line";
        i += 1;
      } else if (ch === "/" && next === "*") {
        state = "block";
        i += 1;
      }
    } else if (state === "sq" || state === "dq" || state === "bt") {
      if (ch === "\\") {
        i += 1;
      } else if (
        (state === "sq" && ch === "'") ||
        (state === "dq" && ch === '"') ||
        (state === "bt" && ch === "`")
      ) {
        state = "code";
      }
    } else if (state === "line") {
      if (cyrillicRe.test(ch)) {
        hits.push(line);
        while (i + 1 < source.length && source[i + 1] !== "\n") i += 1;
      }
    } else if (state === "block") {
      if (ch === "*" && next === "/") {
        state = "code";
        i += 1;
      } else if (cyrillicRe.test(ch)) {
        hits.push(line);
        while (i + 1 < source.length && !(source[i + 1] === "*" && source[i + 2] === "/") && source[i + 1] !== "\n") {
          i += 1;
        }
      }
    }

    i += 1;
  }

  return [...new Set(hits)];
}

const files = targets.flatMap((dir) => walk(dir));
const errors = [];

for (const file of files) {
  const content = readFileSync(file, "utf8");
  const lines = findCyrillicComments(content, file.endsWith(".css"));
  for (const line of lines) {
    errors.push(`${relative(root, file)}:${line}: Cyrillic text in code comment — write comments in English`);
  }
}

if (errors.length > 0) {
  console.error(`Comment check failed (${errors.length}):\n${errors.join("\n")}`);
  process.exit(1);
}

console.log(`Comment check passed (${files.length} files)`);
