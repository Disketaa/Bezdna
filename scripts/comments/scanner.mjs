/* Unified comment scanner for the Bezdna comment toolchain.
Discovers source files, routes to language-specific parsers, and returns
normalized comment representations. */

import { execFileSync } from "node:child_process";
import { readdirSync, readFileSync, statSync } from "node:fs";
import { extname, join } from "node:path";

import {
  SOURCE_TARGETS,
  EXCLUDED_DIRS,
  languageForFile,
  isExcludedDir,
  isIgnoredFile,
  buildLineIndex,
  lineColFromOffset,
  groupComments,
} from "./config.mjs";
import { parseComments as parseTS, validateCompilerComments } from "./parsers/typescript.mjs";
import { parseComments as parseRust } from "./parsers/rust.mjs";
import { parseComments as parseCSS } from "./parsers/css.mjs";
import { parseComments as parsePython } from "./parsers/python.mjs";
import { parseComments as parsePowerShell } from "./parsers/powershell.mjs";
import { parseComments as parseToml } from "./parsers/toml.mjs";
import { parseComments as parseYaml } from "./parsers/yaml.mjs";
import { parseComments as parseJsonc } from "./parsers/jsonc.mjs";
import { parseComments as parseHtml } from "./parsers/html.mjs";

const PARSERS = {
  typescript: parseTS,
  rust: parseRust,
  css: parseCSS,
  python: parsePython,
  powershell: parsePowerShell,
  toml: parseToml,
  yaml: parseYaml,
  jsonc: parseJsonc,
  html: parseHtml,
};

export function walkDir(dir, out = []) {
  let entries;
  try {
    entries = readdirSync(dir, { withFileTypes: true });
  } catch (err) {
    // Directory not accessible - skip silently
    return out;
  }
  for (const entry of entries) {
    const full = join(dir, entry.name);
    if (entry.isDirectory()) {
      if (isExcludedDir(entry.name)) continue;
      walkDir(full, out);
    } else {
      const dot = entry.name.lastIndexOf(".");
      if (dot < 0) continue;
      const lang = languageForFile(full);
      if (!lang) continue;
      if (isIgnoredFile(full)) continue;
      out.push({ file: full, language: lang });
    }
  }
  return out;
}

function excludedReason(relativePath) {
  const parts = relativePath.split("/");
  for (const part of parts.slice(0, -1)) {
    if (EXCLUDED_DIRS.has(part)) return `excluded-directory:${part}`;
  }
  if (isIgnoredFile(join(process.cwd(), relativePath))) return "ignored-file";
  const ext = extname(relativePath).toLowerCase();
  if (!languageForFile(relativePath)) {
    return `unsupported-extension:${ext || "(none)"}`;
  }
  return null;
}

function gitFiles() {
  const output = execFileSync(
    "git",
    ["ls-files", "-z", "--cached", "--others", "--exclude-standard"],
    { cwd: process.cwd(), encoding: "utf8", maxBuffer: 32 * 1024 * 1024 },
  );
  return output.split("\0").filter(Boolean);
}

/* Repository-wide, Git-based discovery. Tracked and non-ignored untracked files
are considered; generated/vendored dependency/build directories are excluded. */
export function discoverRepository() {
  let candidates;
  let mode;
  try {
    candidates = gitFiles();
    mode = "git";
  } catch {
    candidates = [];
    for (const target of SOURCE_TARGETS) {
      const rel = target.slice(process.cwd().length + 1).replace(/\\/g, "/");
      const found = [];
      walkDir(target, found);
      candidates.push(...found.map((entry) => join(rel, entry.file.slice(target.length + 1)).replace(/\\/g, "/")));
    }
    mode = "filesystem";
  }

  const files = [];
  const excluded = [];
  let sourceBytes = 0;
  for (const rel of [...new Set(candidates)].sort((a, b) => a.localeCompare(b))) {
    const reason = excludedReason(rel);
    if (reason) {
      excluded.push({ file: rel, reason });
      continue;
    }
    const language = languageForFile(rel);
    const absolute = join(process.cwd(), rel);
    try {
      sourceBytes += statSync(absolute).size;
    } catch {
      excluded.push({ file: rel, reason: "unreadable" });
      continue;
    }
    files.push({ file: absolute, relative: rel, language });
  }
  return { files, excluded, mode, sourceBytes };
}

export function discoverFiles(targets) {
  if (Array.isArray(targets)) {
    const files = [];
    for (const target of targets) walkDir(target, files);
    files.sort((a, b) => a.file.localeCompare(b.file));
    return files;
  }
  return discoverRepository().files;
}

export function parseFile(filePath, language) {
  let source;
  try {
    source = readFileSync(filePath, "utf8");
  } catch (err) {
    return {
      file: filePath,
      language,
      error: `Cannot read file: ${err.message}`,
      comments: [],
      parserError: true,
    };
  }

  const parser = PARSERS[language];
  if (!parser) {
    return {
      file: filePath,
      language,
      error: `No parser for language: ${language}`,
      comments: [],
      parserError: true,
    };
  }

  let comments;
  try {
    comments = parser(source, filePath);
  } catch (err) {
    // Do not silently treat parser failures as clean files
    return {
      file: filePath,
      language,
      error: `Parser error: ${err.message}`,
      comments: [],
      parserError: true,
    };
  }

  /* Normalize comment representation. Offsets are UTF-16 code-unit offsets
  into the decoded source; lines are 1-based, columns 0-based. */
  const index = buildLineIndex(source);
  const normalized = comments.map((c) => ({
    file: filePath,
    language,
    kind: c.kind, // "line" | "block"
    doc: c.doc === true,
    start: c.start,
    end: c.end,
    startLine: c.startLine,
    endLine: c.endLine,
    startColumn: lineColFromOffset(index, c.start).column,
    endColumn: lineColFromOffset(index, Math.max(c.start, c.end - 1)).column,
    text: c.text,
    trailing: c.trailing ?? false,
    contentLines: c.contentLines ?? 0,
    protected: false,
    syntaxProtected: false,
    semanticProtected: false,
    protectionReasons: [],
    semanticReasons: [],
  }));

  const blocks = groupComments(normalized);

  let validation = null;
  if (language === "typescript") {
    validation = validateCompilerComments(source, normalized, filePath);
  }

  return {
    file: filePath,
    language,
    error: validation && !validation.ok ? validation.message : null,
    validationError: validation && !validation.ok ? validation.message : null,
    validation,
    comments: normalized,
    blocks,
    parserError: false,
  };
}

export function scanFiles(targets) {
  const files = discoverFiles(targets);
  const results = [];
  for (const f of files) {
    results.push(parseFile(f.file, f.language));
  }
  return results;
}

export function allComments(results) {
  const all = [];
  for (const r of results) {
    for (const c of r.comments) {
      all.push(c);
    }
  }
  return all;
}

export function summary(results) {
  let totalFiles = 0;
  let totalComments = 0;
  let totalBlocks = 0;
  let parserErrors = 0;
  const byLanguage = {};
  for (const r of results) {
    totalFiles++;
    if (r.parserError) {
      parserErrors++;
      continue;
    }
    totalComments += r.comments.length;
    totalBlocks += (r.blocks ?? []).length;
    const lang = r.language;
    if (!byLanguage[lang]) {
      byLanguage[lang] = {
        files: 0,
        comments: 0,
        blocks: 0,
        lineComments: 0,
        blockComments: 0,
      };
    }
    byLanguage[lang].files++;
    byLanguage[lang].comments += r.comments.length;
    byLanguage[lang].blocks += (r.blocks ?? []).length;
    for (const c of r.comments) {
      if (c.kind === "line") byLanguage[lang].lineComments++;
      else byLanguage[lang].blockComments++;
    }
  }
  return { totalFiles, totalComments, totalBlocks, parserErrors, byLanguage };
}
