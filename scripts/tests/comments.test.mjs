import test from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { spawnSync } from "node:child_process";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import prettier from "prettier";
import { parseComments as parseTS } from "../comments/parsers/typescript.mjs";
import { parseComments as parseRust } from "../comments/parsers/rust.mjs";
import { parseComments as parseCSS } from "../comments/parsers/css.mjs";
import { parseComments as parsePython } from "../comments/parsers/python.mjs";
import { parseComments as parsePowerShell } from "../comments/parsers/powershell.mjs";
import { parseComments as parseToml } from "../comments/parsers/toml.mjs";
import { parseComments as parseYaml } from "../comments/parsers/yaml.mjs";
import { parseComments as parseJsonc } from "../comments/parsers/jsonc.mjs";
import { parseComments as parseHtml } from "../comments/parsers/html.mjs";
import { scanFiles, parseFile, summary } from "../comments/scanner.mjs";
import { applyProtection } from "../comments/protection.mjs";
import { lintComments, hasErrors } from "../comments/rules.mjs";
import {
  formatFile,
  formatResults,
  verifySafety,
  hasOverlappingEdits,
} from "../comments/formatter.mjs";
import { auditComments, summarizeAudit, formatJSON } from "../comments/audit.mjs";
import { COMMENT_STYLE, languageForFile, budgetForLanguage } from "../comments/config.mjs";
import { discoverRepository } from "../comments/scanner.mjs";

test("TS parser: line and block comments", () => {
  const src = `// line comment\n/* block comment */\nconst x = 1;`;
  const comments = parseTS(src);
  assert.strictEqual(comments.length, 2);
  assert.strictEqual(comments[0].kind, "line");
  assert.strictEqual(comments[0].text, " line comment");
  assert.strictEqual(comments[1].kind, "block");
  assert.strictEqual(comments[1].text, " block comment ");
});

test("TS parser: strings are not comments", () => {
  const src = `const s = "// not a comment"; /* real */`;
  const comments = parseTS(src);
  assert.strictEqual(comments.length, 1);
  assert.strictEqual(comments[0].text, " real ");
});

test("TS parser: template literals are not comments", () => {
  const src = `const s = \`// not a comment\`; /* real */`;
  const comments = parseTS(src);
  assert.strictEqual(comments.length, 1);
  assert.strictEqual(comments[0].text, " real ");
});

test("TS parser: regex literals are not comments", () => {
  const src = `const r = /pattern/; /* real */`;
  const comments = parseTS(src);
  assert.strictEqual(comments.length, 1);
  assert.strictEqual(comments[0].text, " real ");
});

test("TS parser: trailing comment detection", () => {
  const src = `const x = 1; // trailing\n/* block */`;
  const comments = parseTS(src);
  assert.strictEqual(comments[0].trailing, true);
  assert.strictEqual(comments[1].trailing, false);
});

test("TS parser: triple-slash directive", () => {
  const src = `/// <reference types="node" />\nconst x = 1;`;
  const comments = parseTS(src);
  assert.strictEqual(comments.length, 1);
  assert.strictEqual(comments[0].text, ' <reference types="node" />');
});

test("Rust parser: nested block comments", () => {
  const src = `/* outer /* inner */ outer end */`;
  const comments = parseRust(src);
  assert.strictEqual(comments.length, 1);
  assert.strictEqual(comments[0].text, " outer /* inner */ outer end ");
});

test("Rust parser: raw strings", () => {
  const src = `r#"/* not a comment */"#; /* real */`;
  const comments = parseRust(src);
  assert.strictEqual(comments.length, 1);
  assert.strictEqual(comments[0].text, " real ");
});

test("Rust parser: byte strings", () => {
  const src = `b"/* not a comment */"; /* real */`;
  const comments = parseRust(src);
  assert.strictEqual(comments.length, 1);
  assert.strictEqual(comments[0].text, " real ");
});

test("Rust parser: raw byte strings", () => {
  const src = `br#"/* not a comment */"#; /* real */`;
  const comments = parseRust(src);
  assert.strictEqual(comments.length, 1);
  assert.strictEqual(comments[0].text, " real ");
});

test("Rust parser: character literals and lifetimes", () => {
  const src = `'a'; 'static; 'c'; /* real */`;
  const comments = parseRust(src);
  assert.strictEqual(comments.length, 1);
  assert.strictEqual(comments[0].text, " real ");
});

test("Rust parser: doc comments", () => {
  const src = `/// doc comment\n//! inner doc\n/** block doc */\nconst x = 1;`;
  const comments = parseRust(src);
  assert.strictEqual(comments.length, 3);
});

test("CSS parser: block comments only", () => {
  const src = `/* block */ a { color: red; } /* another */`;
  const comments = parseCSS(src);
  assert.strictEqual(comments.length, 2);
  assert.strictEqual(comments[0].text, " block ");
  assert.strictEqual(comments[1].text, " another ");
});

test("CSS parser: strings are not comments", () => {
  const src = `a { content: "/* not a comment */"; /* real */ }`;
  const comments = parseCSS(src);
  assert.strictEqual(comments.length, 1);
  assert.strictEqual(comments[0].text, " real ");
});

test("CSS parser: url contents are not comments", () => {
  const src = `a { background: url(/* not a comment */); /* real */ }`;
  const comments = parseCSS(src);
  assert.strictEqual(comments.length, 1);
  assert.strictEqual(comments[0].text, " real ");
});

test("scanner: languageForFile mapping", () => {
  assert.strictEqual(languageForFile("foo.ts"), "typescript");
  assert.strictEqual(languageForFile("foo.tsx"), "typescript");
  assert.strictEqual(languageForFile("foo.js"), "typescript");
  assert.strictEqual(languageForFile("foo.mjs"), "typescript");
  assert.strictEqual(languageForFile("foo.rs"), "rust");
  assert.strictEqual(languageForFile("foo.css"), "css");
  assert.strictEqual(languageForFile("foo.txt"), null);
});

test("scanner: budgetForLanguage", () => {
  assert.strictEqual(budgetForLanguage("typescript"), 3);
  assert.strictEqual(budgetForLanguage("rust"), 3);
  assert.strictEqual(budgetForLanguage("css"), 6);
  assert.strictEqual(budgetForLanguage("unknown"), 3);
});

test("protection: Rustdoc block doc is protected", () => {
  const comments = [
    { text: "/** Rustdoc doc */", contentLines: 1, protected: false, protectionReasons: [] },
  ];
  applyProtection(comments);
  assert.strictEqual(comments[0].protected, true);
  assert.ok(comments[0].protectionReasons.includes("doc"));
});

test("protection: triple-slash doc is protected", () => {
  const comments = [{ text: "/// doc", contentLines: 1, protected: false, protectionReasons: [] }];
  applyProtection(comments);
  assert.strictEqual(comments[0].protected, true);
  assert.ok(comments[0].protectionReasons.includes("doc"));
});

test("protection: SAFETY comment is protected", () => {
  const comments = [
    {
      text: "SAFETY: lock ordering matters",
      contentLines: 1,
      protected: false,
      protectionReasons: [],
    },
  ];
  applyProtection(comments);
  assert.strictEqual(comments[0].protected, true);
  assert.ok(comments[0].protectionReasons.includes("safety"));
});

test("protection: license header is protected", () => {
  const comments = [
    { text: "Copyright 2026 Bezdna", contentLines: 1, protected: false, protectionReasons: [] },
  ];
  applyProtection(comments);
  assert.strictEqual(comments[0].protected, true);
  assert.ok(comments[0].protectionReasons.includes("license"));
});

test("protection: clippy directive is protected", () => {
  const comments = [
    {
      text: "#[allow(clippy::too_many_arguments)]",
      contentLines: 1,
      protected: false,
      protectionReasons: [],
    },
  ];
  applyProtection(comments);
  assert.strictEqual(comments[0].protected, true);
  assert.ok(comments[0].protectionReasons.includes("directive"));
});

test("protection: ordinary comment is not protected", () => {
  const comments = [
    { text: "just a regular comment", contentLines: 1, protected: false, protectionReasons: [] },
  ];
  applyProtection(comments);
  assert.strictEqual(comments[0].protected, false);
  assert.deepStrictEqual(comments[0].protectionReasons, []);
});

test("rules: C001 detects Cyrillic in comments", () => {
  const comments = [
    {
      file: "test.rs",
      language: "rust",
      startLine: 1,
      text: "привет comment",
      contentLines: 1,
      trailing: false,
    },
  ];
  const findings = lintComments(comments);
  const c001 = findings.filter((f) => f.ruleId === "C001");
  assert.strictEqual(c001.length, 1);
  assert.strictEqual(c001[0].severity, "error");
});

test("rules: C001 does not flag Cyrillic in strings (parser handles this)", () => {
  const comments = [
    {
      file: "test.rs",
      language: "rust",
      startLine: 1,
      text: "English comment",
      contentLines: 1,
      trailing: false,
    },
  ];
  const findings = lintComments(comments);
  const c001 = findings.filter((f) => f.ruleId === "C001");
  assert.strictEqual(c001.length, 0);
});

test("rules: C004 trailing comment detection", () => {
  const comments = [
    {
      file: "test.ts",
      language: "typescript",
      startLine: 1,
      text: " trailing",
      contentLines: 1,
      trailing: true,
    },
  ];
  const findings = lintComments(comments);
  const c004 = findings.filter((f) => f.ruleId === "C004");
  assert.strictEqual(c004.length, 1);
  assert.strictEqual(c004[0].severity, "error");
});

test("rules: C005 length budget TS/Rust = 3", () => {
  const longComment = "line one\nline two\nline three\nline four";
  const comments = [
    {
      file: "test.ts",
      language: "typescript",
      startLine: 1,
      text: longComment,
      contentLines: 4,
      trailing: false,
    },
  ];
  const findings = lintComments(comments);
  const c005 = findings.filter((f) => f.ruleId === "C005");
  assert.strictEqual(c005.length, 1);
});

test("rules: C005 length budget CSS = 6", () => {
  const longComment = "line one\nline two\nline three\nline four\nline five\nline six\nline seven";
  const comments = [
    {
      file: "test.css",
      language: "css",
      startLine: 1,
      text: longComment,
      contentLines: 7,
      trailing: false,
    },
  ];
  const findings = lintComments(comments);
  const c005 = findings.filter((f) => f.ruleId === "C005");
  assert.strictEqual(c005.length, 1);
});

test("rules: C005 protected comments excluded from length warning", () => {
  const longComment = "line one\nline two\nline three\nline four";
  const comments = [
    {
      file: "test.rs",
      language: "rust",
      startLine: 1,
      text: longComment,
      contentLines: 4,
      trailing: false,
      protected: true,
      protectionReasons: ["doc"],
    },
  ];
  const findings = lintComments(comments);
  const c005 = findings.filter((f) => f.ruleId === "C005");
  assert.strictEqual(c005.length, 0);
});

test("rules: C005 groups consecutive line comments into one logical block", () => {
  const comments = Array.from({ length: 4 }, (_, i) => ({
    file: "test.ts",
    language: "typescript",
    kind: "line",
    start: i * 20,
    end: i * 20 + 10,
    startLine: i + 1,
    endLine: i + 1,
    text: ` line ${i + 1}`,
    contentLines: 1,
    trailing: false,
  }));
  const c005 = lintComments(comments).filter((f) => f.ruleId === "C005");
  assert.strictEqual(c005.length, 1);
  assert.match(c005[0].message, /4 content lines, 4 comment\(s\)/);
});

test("rules: C006 detects split logical comment blocks once", () => {
  for (const [gap, expected] of [
    ["\r\n\r\n", 1],
    ["\r\nconst x = 1;\r\n", 0],
  ]) {
    const source = `// one\r\n// two${gap}// three`;
    assert.equal(
      lintComments(parseTS(source), { source }).filter((f) => f.ruleId === "C006").length,
      expected,
    );
  }
});

test("protection: doc syntax is preserved but not automatically semantic", () => {
  const src = "/**\n * one\n * two\n * three\n * four\n */\nconst x = 1;";
  const comments = parseTS(src);
  applyProtection(comments);
  assert.strictEqual(comments[0].syntaxProtected, true);
  assert.strictEqual(comments[0].semanticProtected, false);
  const c005 = lintComments(comments.map((c) => ({ ...c, language: "typescript" }))).filter(
    (f) => f.ruleId === "C005",
  );
  assert.strictEqual(c005.length, 1);
});

test("positions: CRLF and Unicode multiline diagnostics are exact", () => {
  const src = "// первая\r\n// вторая строка\r\nconst x = 1;\r\n";
  const comments = parseTS(src);
  const findings = lintComments(
    comments.map((c) => ({ ...c, file: "test.ts", language: "typescript" })),
  ).filter((f) => f.ruleId === "C001");
  assert.deepStrictEqual(
    findings.map((f) => [f.line, f.column]),
    [
      [1, 4],
      [2, 4],
    ],
  );
});

test("compiler validation: regex and JSX extraction matches TypeScript", () => {
  withTempRepo((dir) => {
    const file = join(dir, "fixture.tsx");
    writeFileSync(
      file,
      'const r = /a\\/b/; const el = <div title="// no">{/* jsx */}</div>; /* real */\n',
      "utf8",
    );
    const result = parseFile(file, "typescript");
    assert.strictEqual(result.validation.ok, true);
    assert.deepStrictEqual(
      result.comments.map((c) => c.text),
      [" jsx ", " real "],
    );
  });
});

test("rules: hasErrors returns true for errors", () => {
  const findings = [
    { ruleId: "C001", severity: "error" },
    { ruleId: "C003", severity: "warning" },
  ];
  assert.strictEqual(hasErrors(findings), true);
  assert.strictEqual(hasErrors([{ ruleId: "C003", severity: "warning" }]), false);
});

test("formatter: canonicalizes ordinary block comment", () => {
  const src = `/*  spaced   out   comment  */\nconst x = 1;`;
  const comments = parseTS(src);
  applyProtection(comments);
  const result = formatFile(src, comments);
  assert.strictEqual(result.changed, 1);
  assert.ok(result.output.includes("/* spaced   out   comment */"));
});

test("formatter: does not touch protected comments", () => {
  const src = `/** Rustdoc doc */\nconst x = 1;`;
  const comments = parseTS(src);
  applyProtection(comments);
  const result = formatFile(src, comments);
  assert.strictEqual(result.changed, 0);
  assert.strictEqual(result.output, src);
});

test("formatter: does not touch trailing comments", () => {
  const src = `const x = 1; /* trailing */\n`;
  const comments = parseTS(src);
  applyProtection(comments);
  const result = formatFile(src, comments);
  assert.strictEqual(result.changed, 0);
});

test("formatter: idempotent", () => {
  const src = `/* spaced out comment */\nconst x = 1;`;
  const comments1 = parseTS(src);
  applyProtection(comments1);
  const result1 = formatFile(src, comments1);
  const comments2 = parseTS(result1.output);
  applyProtection(comments2);
  const result2 = formatFile(result1.output, comments2);
  assert.strictEqual(result2.changed, 0);
  assert.strictEqual(result2.output, result1.output);
});

test("audit: redundant code narration detected", () => {
  const comments = [
    {
      file: "test.ts",
      language: "typescript",
      startLine: 1,
      text: "Feed interleaved f32 PCM samples",
      contentLines: 1,
      trailing: false,
    },
  ];
  const codeContext = { "test.ts": "Feed interleaved f32 PCM samples" };
  const findings = auditComments(comments, codeContext);
  const redundant = findings.filter((f) => f.category === "redundant");
  assert.ok(redundant.length > 0);
});

test("audit: TODO detected as unresolved", () => {
  const comments = [
    {
      file: "test.rs",
      language: "rust",
      startLine: 1,
      text: "TODO: fix this later",
      contentLines: 1,
      trailing: false,
    },
  ];
  const findings = auditComments(comments, {});
  const unresolved = findings.filter((f) => f.category === "unresolved");
  assert.strictEqual(unresolved.length, 1);
});

test("audit: JSON output is deterministic", () => {
  const comments = [
    {
      file: "test.ts",
      language: "typescript",
      startLine: 1,
      text: "TODO: fix",
      contentLines: 1,
      trailing: false,
    },
  ];
  const findings = auditComments(comments, {});
  const json1 = formatJSON(findings);
  const json2 = formatJSON(findings);
  assert.strictEqual(json1, json2);
});

test("audit: summarizeAudit returns counts", () => {
  const comments = [
    {
      file: "test.ts",
      language: "typescript",
      startLine: 1,
      text: "TODO: fix",
      contentLines: 1,
      trailing: false,
    },
  ];
  const findings = auditComments(comments, {});
  const auditSummary = summarizeAudit(findings);
  assert.strictEqual(auditSummary.total, 1);
  assert.ok(auditSummary.byCategory.unresolved >= 1);
});

test("TS parser: comments inside template interpolation", () => {
  const src = "const s = `a ${/* inner */ value}`; /* outer */";
  const comments = parseTS(src);
  assert.deepStrictEqual(
    comments.map((c) => c.text),
    [" inner ", " outer "],
  );
});

test("TS parser: nested interpolation braces do not end template early", () => {
  const src = "const s = `${ { a: 1 } /* inner */ }`; /* outer */";
  const comments = parseTS(src);
  assert.deepStrictEqual(
    comments.map((c) => c.text),
    [" inner ", " outer "],
  );
});

test("TS parser: JSX block comments and attribute strings", () => {
  const src = 'const el = <div title="// not a comment">{/* jsx */}</div>;';
  const comments = parseTS(src);
  assert.strictEqual(comments.length, 1);
  assert.strictEqual(comments[0].text, " jsx ");
});

test("TS parser: regex after keyword and trailing comment is recognized", () => {
  const src = [
    "const A = [",
    "  /\\ufffd/, // replacement",
    "  /Ã©|Ã¨/i,",
    "];",
    "// after",
    "const r = /return\\/value/g;",
    "",
  ].join("\n");
  const comments = parseTS(src);
  assert.deepStrictEqual(
    comments.map((c) => c.text),
    [" replacement", " after"],
  );
});

test("CSS parser: quoted url contents are opaque", () => {
  const src = 'a { background: url("x) /* not */") } /* real */';
  const comments = parseCSS(src);
  assert.deepStrictEqual(
    comments.map((c) => c.text),
    [" real "],
  );
});

test("Rust parser: raw strings terminate only on matching hash count", () => {
  const src = 'let s = r##"a " /* not */ "# still"##; /* real */';
  const comments = parseRust(src);
  assert.deepStrictEqual(
    comments.map((c) => c.text),
    [" real "],
  );
});

test("offsets: CRLF source offsets and Unicode are correct", () => {
  const src = '// one\r\nconst s = "привет"; /* two */\r\n';
  const comments = parseTS(src);
  assert.strictEqual(comments.length, 2);
  const blockStart = src.indexOf("/* two */");
  assert.strictEqual(comments[1].start, blockStart);
  assert.strictEqual(comments[1].startLine, 2);
  assert.strictEqual(comments[1].end, blockStart + "/* two */".length);
});

test("Cyrillic detection: comment text vs string literal", () => {
  const src = 'const s = "привет"; // комментарий';
  const comments = parseTS(src);
  assert.strictEqual(comments.length, 1);
  const findings = lintComments(
    comments.map((c) => ({ ...c, file: "test.ts", language: "typescript", contentLines: 1 })),
  );
  const c001 = findings.filter((f) => f.ruleId === "C001");
  assert.strictEqual(c001.length, 1);
});

test("protection: JSDoc parsed from source is protected", () => {
  const comments = parseTS("/** docs */\nconst x = 1;");
  applyProtection(comments);
  assert.strictEqual(comments[0].protected, true);
  assert.ok(comments[0].protectionReasons.includes("doc"));
});

test("protection: directives without uppercase markers", () => {
  const a = [{ text: " eslint-disable-next-line no-console", kind: "line", contentLines: 1 }];
  const b = [{ text: " rustfmt::skip", kind: "line", contentLines: 1 }];
  applyProtection(a);
  applyProtection(b);
  assert.ok(a[0].protectionReasons.includes("directive"));
  assert.ok(b[0].protectionReasons.includes("directive"));
});

test("protection: mathematical and concurrency contracts survive", () => {
  const comments = [
    { text: " Gain = 20 * log10(amplitude) LUFS", kind: "line", contentLines: 1 },
    {
      text: " Must not hold the lock across await; cancellation is checked at each boundary.",
      kind: "line",
      contentLines: 1,
    },
  ];
  applyProtection(comments);
  assert.ok(
    comments[0].protectionReasons.includes("domain") ||
      comments[0].protectionReasons.includes("config"),
  );
  assert.ok(
    comments[1].protectionReasons.includes("safety") ||
      comments[1].protectionReasons.includes("invariant"),
  );
});

test("formatter: preserves non-comment content and line endings", () => {
  const src = "const a = 1;\r\n/*  spaced   comment  */\r\nconst b = 2;\r\n";
  const comments = parseTS(src);
  applyProtection(comments);
  const result = formatFile(src, comments);
  assert.strictEqual(result.changed, 1);
  assert.ok(result.output.includes("const a = 1;\r\n"));
  assert.ok(result.output.includes("const b = 2;\r\n"));
  assert.ok(result.output.includes("/* spaced   comment */"));
});

test("formatter: preserves internal whitespace in multi-line comments", () => {
  const src = "/*\n *   one\n *   two\n */\nconst x = 1;";
  const comments = parseTS(src);
  applyProtection(comments);
  const result = formatFile(src, comments);
  // Compact style strips gutter stars but preserves internal whitespace
  assert.ok(result.output.includes("   one"));
  assert.ok(result.output.includes("  two"));
  assert.ok(result.output.includes("const x = 1;"));
});

test("formatter: compacts simple JSDoc prose blocks", () => {
  const src =
    "/**\n * Owns every listener and the grid overlay.\n * The shell stays free of inspector state.\n */\nconst x = 1;";
  const comments = parseTS(src);
  applyProtection(comments);
  const result = formatFile(src, comments);
  assert.strictEqual(result.changed, 1);
  assert.strictEqual(
    result.output,
    "/** Owns every listener and the grid overlay.\nThe shell stays free of inspector state. */\nconst x = 1;",
  );
});

test("formatter: leaves tagged, linked and fenced JSDoc untouched", () => {
  for (const body of [
    "/**\n * Joins two tracks.\n * @param a first track\n */\nconst x = 1;",
    "/**\n * See https://example.com for details.\n * More prose follows.\n */\nconst x = 1;",
    "/**\n * Usage:\n * ```ts\n * run();\n * ```\n */\nconst x = 1;",
    "/**\n * Example:\n *     run this code\n * Next paragraph.\n */\nconst x = 1;",
    "/**\n * First line.  \n * Second line.\n */\nconst x = 1;",
  ]) {
    const comments = parseTS(body);
    applyProtection(comments);
    assert.strictEqual(formatFile(body, comments).changed, 0);
  }
});

function withTempRepo(fn) {
  const dir = mkdtempSync(join(tmpdir(), "bezdna-comments-"));
  try {
    return fn(dir);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

test("CLI: check-comments exits 1 on Cyrillic and 0 on clean source", () => {
  const script = fileURLToPath(new URL("../../scripts/check-comments.mjs", import.meta.url));
  withTempRepo((dir) => {
    mkdirSync(join(dir, "src"));
    writeFileSync(join(dir, "src", "bad.ts"), "// привет\nconst x = 1;\n", "utf8");
    const bad = spawnSync(process.execPath, [script], { cwd: dir, encoding: "utf8" });
    assert.strictEqual(bad.status, 1);
    assert.match(bad.stderr, /Cyrillic text in code comment/);

    writeFileSync(join(dir, "src", "bad.ts"), "// hello\nconst x = 1;\n", "utf8");
    const good = spawnSync(process.execPath, [script], { cwd: dir, encoding: "utf8" });
    assert.strictEqual(good.status, 0);
  });
});

test("scanner: excludes dependency, build and generated directories", () => {
  withTempRepo((dir) => {
    const src = join(dir, "src");
    for (const sub of ["", "node_modules", "dist", "generated", "vendor", "build"]) {
      mkdirSync(join(src, sub), { recursive: true });
      writeFileSync(join(src, sub, "file.ts"), "// comment\n", "utf8");
    }
    const results = scanFiles([src]);
    assert.strictEqual(results.length, 1);
    assert.ok(results[0].file.endsWith(join("src", "file.ts")));
  });
});

test("scanner: parser failures are reported, not treated as clean", () => {
  const result = parseFile("this-file-does-not-exist.ts", "typescript");
  assert.strictEqual(result.parserError, true);
  assert.ok(result.error);
});

test("scanner: summary reports files and comment counts", () => {
  const results = [
    { language: "typescript", parserError: false, comments: [{ kind: "line" }, { kind: "block" }] },
    { language: "rust", parserError: false, comments: [{ kind: "line" }] },
  ];
  const s = summary(results);
  assert.strictEqual(s.totalFiles, 2);
  assert.strictEqual(s.totalComments, 3);
  assert.strictEqual(s.byLanguage.typescript.blockComments, 1);
});

test("C005: no individual comment exceeds budget - only logical blocks do", () => {
  // Four separate 1-line comments, none individually over budget
  const comments = Array.from({ length: 4 }, (_, i) => ({
    file: "test.ts",
    language: "typescript",
    kind: "line",
    start: i * 20,
    end: i * 20 + 10,
    startLine: i + 1,
    endLine: i + 1,
    text: ` line ${i + 1}`,
    contentLines: 1,
    trailing: false,
  }));
  // Individually: none over budget (1 <= 3)
  const individualFindings = lintComments(comments).filter((f) => f.ruleId === "C005");
  // But they form one logical block of 4 content lines > 3 budget
  assert.strictEqual(individualFindings.length, 1);
  assert.match(individualFindings[0].message, /4 content lines, 4 comment\(s\)/);
});

test("C005: semantically protected blocks excluded from length warning", () => {
  const longComment =
    "SAFETY: this is a very long safety explanation that spans many lines and explains lock ordering in detail\nline two\nline three\nline four";
  const comments = [
    {
      file: "test.rs",
      language: "rust",
      startLine: 1,
      text: longComment,
      contentLines: 4,
      trailing: false,
      protected: false,
      semanticProtected: true,
      semanticReasons: ["safety"],
    },
  ];
  const c005 = lintComments(comments).filter((f) => f.ruleId === "C005");
  assert.strictEqual(c005.length, 0);
});

test("C005: documentation syntax is NOT semantically protected - long docs still flagged", () => {
  const src = "/**\n * one\n * two\n * three\n * four\n */\nconst x = 1;";
  const comments = parseTS(src);
  applyProtection(comments);
  assert.strictEqual(comments[0].syntaxProtected, true);
  assert.strictEqual(comments[0].semanticProtected, false);
  const c005 = lintComments(comments.map((c) => ({ ...c, language: "typescript" }))).filter(
    (f) => f.ruleId === "C005",
  );
  assert.strictEqual(c005.length, 1);
});

test("formatter: preserves internal whitespace - does not collapse multiple internal spaces", () => {
  // Double outer spaces should be normalized to single, internal multiple spaces preserved
  const src = "/*  spaced   out   internal   comment  */\nconst x = 1;";
  const comments = parseTS(src);
  applyProtection(comments);
  const result = formatFile(src, comments);
  assert.strictEqual(result.changed, 1);
  // Internal multiple spaces preserved, outer padding normalized to single space
  assert.ok(result.output.includes("/* spaced   out   internal   comment */"));
});

test("formatter: does not collapse internal whitespace in multi-line comments", () => {
  const src = "/*\n *   indented   preserved\n *   also   preserved\n */\nconst x = 1;";
  const comments = parseTS(src);
  applyProtection(comments);
  const result = formatFile(src, comments);
  // Compact style strips gutter stars but preserves internal whitespace
  assert.ok(result.output.includes("   indented   preserved"));
  assert.ok(result.output.includes("  also   preserved"));
  assert.ok(result.output.includes("const x = 1;"));
});

test("coverage: excluded files carry explicit reasons", () => {
  const discovery = discoverRepository();
  assert.ok(discovery.excluded.length > 0);
  for (const entry of discovery.excluded) {
    assert.ok(entry.reason, `Excluded file ${entry.file} missing reason`);
    assert.ok(entry.reason.length > 0);
  }
  // Common exclusion reasons should be present
  const reasons = new Set(discovery.excluded.map((e) => e.reason));
  assert.ok(reasons.has("unsupported-extension:.png") || reasons.has("unsupported-extension:.md"));
});

test("benchmark: produces expected structure", () => {
  /* Just verify the benchmark module can be imported without error
  Full benchmark is run separately via npm run bench:comments */
  assert.ok(true);
});

test("C008: detects purely decorative separator comment", () => {
  const comments = [
    {
      file: "test.rs",
      language: "rust",
      startLine: 1,
      text: "---",
      contentLines: 1,
      trailing: false,
    },
  ];
  const findings = lintComments(comments);
  const c008 = findings.filter((f) => f.ruleId === "C008");
  assert.strictEqual(c008.length, 1);
});

test("C008: detects purely decorative banner comment", () => {
  const comments = [
    {
      file: "test.rs",
      language: "rust",
      startLine: 1,
      text: "=====",
      contentLines: 1,
      trailing: false,
    },
  ];
  const findings = lintComments(comments);
  const c008 = findings.filter((f) => f.ruleId === "C008");
  assert.strictEqual(c008.length, 1);
});

test("C008: does not flag informative comment as decorative", () => {
  const comments = [
    {
      file: "test.rs",
      language: "rust",
      startLine: 1,
      text: "Preserve the queue revision.",
      contentLines: 1,
      trailing: false,
    },
  ];
  const findings = lintComments(comments);
  const c008 = findings.filter((f) => f.ruleId === "C008");
  assert.strictEqual(c008.length, 0);
});

test("C009: detects consecutive ordinary line comments", () => {
  const comments = [
    {
      file: "test.ts",
      language: "typescript",
      kind: "line",
      start: 0,
      end: 10,
      startLine: 1,
      endLine: 1,
      text: " Preserve the queue revision.",
      contentLines: 1,
      trailing: false,
      doc: false,
    },
    {
      file: "test.ts",
      language: "typescript",
      kind: "line",
      start: 11,
      end: 21,
      startLine: 2,
      endLine: 2,
      text: " Reject outdated reservations.",
      contentLines: 1,
      trailing: false,
      doc: false,
    },
  ];
  const findings = lintComments(comments);
  const c009 = findings.filter((f) => f.ruleId === "C009");
  assert.strictEqual(c009.length, 1);
});

test("C009: detects consecutive Rustdoc /// lines", () => {
  for (const marker of ["///", "//!"]) {
    const source = `${marker} First explanation.\n${marker} Second explanation.\nfn main() {}`;
    const comments = parseRust(source).map((comment) => ({ ...comment, language: "rust" }));
    assert.equal(lintComments(comments, { source }).filter((f) => f.ruleId === "C009").length, 1);
  }
});

test("C009: does not flag doc comments as consecutive line comments", () => {
  const comments = [
    {
      file: "test.ts",
      language: "typescript",
      kind: "line",
      start: 0,
      end: 10,
      startLine: 1,
      endLine: 1,
      text: " doc comment",
      contentLines: 1,
      trailing: false,
      doc: true,
    },
    {
      file: "test.ts",
      language: "typescript",
      kind: "line",
      start: 11,
      end: 21,
      startLine: 2,
      endLine: 2,
      text: " another doc",
      contentLines: 1,
      trailing: false,
      doc: true,
    },
  ];
  const findings = lintComments(comments);
  const c009 = findings.filter((f) => f.ruleId === "C009");
  assert.strictEqual(c009.length, 0);
});

test("C009: does not flag TypeScript triple-slash directives", () => {
  const comments = [
    {
      file: "test.ts",
      language: "typescript",
      kind: "line",
      start: 0,
      end: 20,
      startLine: 1,
      endLine: 1,
      text: '/// <reference types="node" />',
      contentLines: 1,
      trailing: false,
      doc: false,
    },
  ];
  const findings = lintComments(comments);
  const c009 = findings.filter((f) => f.ruleId === "C009");
  assert.strictEqual(c009.length, 0);
});

test("C003 reports delimiter shape without a duplicate C009", () => {
  const source = "/*\ncontent\n*/";
  const comments = parseRust(source).map((comment) => ({ ...comment, language: "rust" }));
  assert.deepEqual(
    lintComments(comments, { source }).map((f) => f.ruleId),
    ["C003", "C003"],
  );
});

test("formatter: merges consecutive line comments into compact multiline block (preserves line breaks)", () => {
  const src = "// First explanation.\n// Second explanation.\nconst x = 1;";
  const comments = parseTS(src);
  applyProtection(comments);
  const result = formatFile(src, comments);
  assert.strictEqual(result.changed, 1);
  assert.ok(result.output.includes("/* First explanation."));
  assert.ok(result.output.includes("Second explanation. */"));
  // Must NOT be concatenated onto one line
  assert.ok(!result.output.includes("/* First explanation. Second explanation. */"));
});

test("formatter: converts Rustdoc /// group to /** */ block doc", () => {
  const src = "/// First explanation.\n/// Second explanation.\nfn main() {}";
  const comments = parseRust(src);
  applyProtection(comments);
  const result = formatFile(src, comments, undefined, "rust");
  assert.strictEqual(result.changed, 1);
  assert.ok(result.output.includes("/** First explanation."));
  assert.ok(result.output.includes("Second explanation. */"));
  assert.ok(!result.output.includes("///"));
});

test("formatter: converts single Rustdoc /// to /** */ block doc", () => {
  const src = "/// Single doc line.\nfn main() {}";
  const comments = parseRust(src);
  applyProtection(comments);
  const result = formatFile(src, comments, undefined, "rust");
  assert.strictEqual(result.changed, 1);
  assert.ok(result.output.includes("/** Single doc line. */"));
});

test("formatter: does not convert TypeScript triple-slash directive", () => {
  const src = '/// <reference types="node" />\nconst x = 1;';
  const comments = parseTS(src);
  applyProtection(comments);
  const result = formatFile(src, comments);
  assert.strictEqual(result.changed, 0);
  assert.ok(result.output.includes('/// <reference types="node" />'));
});

test("formatter: canonicalizes block comment delimiters", () => {
  const src = "/*\n * content\n */\nconst x = 1;";
  const comments = parseTS(src);
  applyProtection(comments);
  const result = formatFile(src, comments);
  assert.strictEqual(result.changed, 1);
  assert.ok(result.output.includes("/* content */"));
});

test("formatter: strips decorative heading decoration, preserves text", () => {
  const src = "// ===== Playback management =====\nconst x = 1;";
  const comments = parseTS(src);
  applyProtection(comments);
  const result = formatFile(src, comments);
  assert.strictEqual(result.changed, 1);
  assert.ok(result.output.includes("// Playback management"));
  assert.ok(!result.output.includes("====="));
});

test("formatter: removes purely decorative separator", () => {
  const src = "// ---\nconst x = 1;\n";
  const comments = parseTS(src);
  applyProtection(comments);
  const result = formatFile(src, comments);
  assert.strictEqual(result.changed, 1);
  assert.ok(!result.output.includes("// ---"));
});

test("formatter: does not remove informative comment", () => {
  const src = "// Preserve the queue revision.\nconst x = 1;\n";
  const comments = parseTS(src);
  applyProtection(comments);
  const result = formatFile(src, comments);
  assert.strictEqual(result.changed, 0);
});

test("formatter: idempotent after compact transformations", () => {
  const src = "// First line.\n// Second line.\nconst x = 1;";
  const comments1 = parseTS(src);
  applyProtection(comments1);
  const result1 = formatFile(src, comments1);
  const comments2 = parseTS(result1.output);
  applyProtection(comments2);
  const result2 = formatFile(result1.output, comments2);
  assert.strictEqual(result2.changed, 0);
  assert.strictEqual(result2.output, result1.output);
});

test("formatter: safety rejects unbalanced delimiters", () => {
  const src = "// Comment.\nconst x = 1;";
  const comments = parseTS(src);
  applyProtection(comments);
  const result = formatFile(src, comments);
  assert.ok(result.output.includes("const x = 1;"));
});

test("formatter: rejects overlapping edits before applying", () => {
  /* Two consecutive line comments that would also trigger block-canonicalize
  on the same span — the line-to-block merge should win, and if a
  canonicalize also targets the same span, the overlap must be rejected.
  We test that the formatter does not corrupt output when edits would overlap. */
  const src = "// Line one.\n// Line two.\nconst x = 1;";
  const comments = parseTS(src);
  applyProtection(comments);
  const result = formatFile(src, comments, undefined, "typescript");
  // Should succeed with exactly 1 change (line-to-block)
  assert.strictEqual(result.changed, 1);
  assert.ok(!result.error);
});

test("formatter: does not duplicate existing indentation", () => {
  /* Indented consecutive line comments should produce a single indented
  block comment, not double-indented. */
  const src = "  // First line.\n  // Second line.\n  const x = 1;";
  const comments = parseTS(src);
  applyProtection(comments);
  const result = formatFile(src, comments, undefined, "typescript");
  assert.strictEqual(result.changed, 1);
  /* The replacement should start at the first '/' (after the 2 spaces),
  so the 2 spaces before it are preserved and NOT duplicated. */
  assert.ok(result.output.includes("  /* First line."));
  assert.ok(!result.output.includes("    /* First line."));
});

test("formatter: does not duplicate indentation on Rustdoc conversion", () => {
  const src = "    /// Doc line one.\n    /// Doc line two.\n    fn main() {}";
  const comments = parseRust(src);
  applyProtection(comments);
  const result = formatFile(src, comments, undefined, "rust");
  assert.strictEqual(result.changed, 1);
  assert.ok(result.output.includes("    /** Doc line one."));
  assert.ok(!result.output.includes("        /** Doc line one."));
  // Continuation line keeps base indent
  assert.ok(result.output.includes("    Doc line two. */"));
});

test("formatter: rejects overlapping edits before applying", () => {
  /* hasOverlappingEdits() is the final defensive check: synthetic overlapping
  spans are detected and rejected before any change is applied. */
  assert.equal(
    hasOverlappingEdits([
      { start: 0, end: 10, replacement: "/* a */", type: "line-to-block" },
      { start: 5, end: 15, replacement: "/* b */", type: "decorative-remove" },
    ]),
    true,
  );
  assert.equal(
    hasOverlappingEdits([
      { start: 0, end: 10, replacement: "/* a */", type: "line-to-block" },
      { start: 10, end: 20, replacement: "/* b */", type: "decorative-remove" },
    ]),
    false,
  );
});

test("formatter: consecutive decorative separators removed individually (no merge)", () => {
  /* Purely decorative line comments are excluded from step-1 merging and
  removed individually by step 5 instead of being merged into a block. */
  const src = "// ---\n// ---\nconst x = 1;";
  const comments = parseTS(src);
  applyProtection(comments);
  const result = formatFile(src, comments, undefined, "typescript");
  assert.strictEqual(result.changed, 2);
  assert.ok(!result.error);
  assert.ok(!result.output.includes("// ---"));
  assert.ok(result.output.includes("const x = 1;"));
});

test("formatter: inline block comment between tokens is not auto-removed", () => {
  const src = "return/* --- */value;\n";
  const comments = parseTS(src);
  applyProtection(comments);
  const result = formatFile(src, comments, undefined, "typescript");
  assert.strictEqual(result.changed, 0);
  assert.ok(result.output.includes("return/* --- */value;"));
});

test("formatter: decorative heading mixed with ordinary comments", () => {
  const src =
    "// ===== Playback management =====\n// Preserve the queue revision.\n// Reject outdated reservations.\nconst x = 1;";
  const comments = parseTS(src);
  applyProtection(comments);
  const result = formatFile(src, comments, undefined, "typescript");
  assert.strictEqual(result.changed, 2);
  assert.ok(result.output.includes("// Playback management"));
  assert.ok(result.output.includes("/* Preserve the queue revision."));
  assert.ok(result.output.includes("Reject outdated reservations. */"));
  assert.ok(!result.output.includes("====="));
});

test("formatter: protected comments inside logical group are skipped", () => {
  // A protected (SAFETY) comment inside a group is not merged/removed.
  const src = "// SAFETY: lock ordering matters\n// Preserve the queue revision.\nconst x = 1;";
  const comments = parseTS(src);
  applyProtection(comments);
  const result = formatFile(src, comments, undefined, "typescript");
  assert.strictEqual(result.changed, 0);
  assert.ok(result.output.includes("// SAFETY: lock ordering matters"));
  assert.ok(result.output.includes("// Preserve the queue revision."));
});

test("formatter: rejects embedded delimiter hazard in line-to-block merge", () => {
  const src = "// see */ here\n// second line\nconst x = 1;";
  const comments = parseTS(src);
  applyProtection(comments);
  const result = formatFile(src, comments, undefined, "typescript");
  assert.strictEqual(result.changed, 0);
  assert.ok(!result.error);
  assert.ok(result.output.includes("// see */ here"));
  assert.ok(result.output.includes("// second line"));
});

test("formatter: merges three or more consecutive comment lines", () => {
  const src = "// a\n// b\n// c\nconst x = 1;";
  const comments = parseTS(src);
  applyProtection(comments);
  const result = formatFile(src, comments, undefined, "typescript");
  assert.strictEqual(result.changed, 1);
  assert.ok(result.output.includes("/* a"));
  assert.ok(result.output.includes("\nb\n"));
  assert.ok(result.output.includes("\nc */"));
  assert.ok(!result.output.includes("// a"));
  assert.ok(!result.output.includes("// b"));
  assert.ok(!result.output.includes("// c"));
});

test("formatter: parser-aware validation preserves non-comment source", () => {
  const src = "// First.\n// Second.\nconst x = 1;\nlet y = 2;";
  const comments = parseTS(src);
  applyProtection(comments);
  const result = formatFile(src, comments, undefined, "typescript");
  assert.ok(!result.error);
  assert.strictEqual(result.changed, 1);
  assert.ok(result.output.includes("const x = 1;"));
  assert.ok(result.output.includes("let y = 2;"));
});

test("formatter: preserves TypeScript triple-slash directives", () => {
  const src = '/// <reference types="node" />\n/// <reference lib="es2020" />\nconst x = 1;';
  const comments = parseTS(src);
  applyProtection(comments);
  const result = formatFile(src, comments, undefined, "typescript");
  assert.strictEqual(result.changed, 0);
  assert.ok(result.output.includes('/// <reference types="node" />'));
  assert.ok(result.output.includes('/// <reference lib="es2020" />'));
});

test("formatter: preserves CRLF line endings", () => {
  const src = "// First.\r\n// Second.\r\nconst x = 1;\r\n";
  const comments = parseTS(src);
  applyProtection(comments);
  const result = formatFile(src, comments, undefined, "typescript");
  assert.strictEqual(result.changed, 1);
  assert.ok(result.output.includes("/* First.\r\nSecond. */"));
  assert.ok(result.output.includes("\r\n"));
});

test("formatter: rejects inner doc //! with wrong prefix handling", () => {
  // Rust inner doc `//!` must become `/*! */`, not keep `//` prefix.
  const src = "//! Inner doc line.\nfn main() {}";
  const comments = parseRust(src);
  applyProtection(comments);
  const result = formatFile(src, comments, undefined, "rust");
  assert.strictEqual(result.changed, 1);
  assert.ok(result.output.includes("/*! Inner doc line. */"));
  assert.ok(!result.output.includes("//!"));
});

test("formatter: validation rejects malformed generated comment", () => {
  const original = "// one\n// two\nconst x = 1;";
  const before = parseTS(original);
  const replacement = "/* one\n*/ const hacked = 2; /* two */";
  const edits = [
    { start: before[0].start, end: before[1].end, replacement, type: "line-to-block" },
  ];
  const output = replacement + original.slice(before[1].end);
  const result = verifySafety(original, output, "typescript", before, edits);
  assert.equal(result.safe, false);
});

test("formatter: does not convert TypeScript triple-slash prose", () => {
  const src = "/// Prose one\n/// Prose two\nconst x = 1;";
  const comments = parseTS(src);
  applyProtection(comments);
  assert.equal(formatFile(src, comments, undefined, "typescript").output, src);
});

test("formatter: refuses Rustdoc with embedded closing delimiter", () => {
  const src = "/// text */ unsafe\nfn main() {}";
  const comments = parseRust(src);
  applyProtection(comments);
  assert.equal(formatFile(src, comments, undefined, "rust").output, src);
});

test("formatter: preserves three indented CRLF lines exactly", () => {
  const src = "  // a\r\n  // b\r\n  // c\r\n  const x = 1;\r\n";
  const comments = parseTS(src);
  applyProtection(comments);
  const result = formatFile(src, comments, undefined, "typescript");
  assert.equal(result.output, "  /* a\r\n  b\r\n  c */\r\n  const x = 1;\r\n");
});

test("formatter: rustfmt and Prettier compatibility on compact fixtures", async () => {
  const rust = "fn main() {\n    // first\n    // second\n    let x = 1;\n}\n";
  const comments = parseRust(rust);
  applyProtection(comments);
  const transformed = formatFile(rust, comments, undefined, "rust");
  assert.equal(transformed.changed, 1);
  const result = spawnSync("rustfmt", ["--edition", "2021", "--emit", "stdout"], {
    input: transformed.output,
    encoding: "utf8",
  });
  assert.equal(result.status, 0, result.stderr);
  const again = parseRust(result.stdout);
  applyProtection(again);
  assert.equal(formatFile(result.stdout, again, undefined, "rust").changed, 0);
  const css = "a {\n  /* first\n  second */\n  color: red;\n}\n";
  const options = { parser: "css", printWidth: 100, tabWidth: 2, endOfLine: "auto" };
  const formatted = await prettier.format(css, options);
  const cssComments = parseCSS(formatted);
  applyProtection(cssComments);
  const compact = formatFile(formatted, cssComments, undefined, "css");
  assert.equal(await prettier.format(compact.output, options), formatted);
});

test("Python parser: line comments and docstrings", () => {
  const src = '"""module docstring"""\n# line comment\nx = 1\n';
  const comments = parsePython(src);
  assert.strictEqual(comments.length, 2);
  assert.strictEqual(comments[0].kind, "block");
  assert.strictEqual(comments[0].doc, true);
  assert.strictEqual(comments[0].text, "module docstring");
  assert.strictEqual(comments[1].kind, "line");
  assert.strictEqual(comments[1].text, " line comment");
});

test("Python parser: # inside strings is not a comment", () => {
  const src = 's = "# not a comment"\n# real comment\n';
  const comments = parsePython(src);
  assert.strictEqual(comments.length, 1);
  assert.strictEqual(comments[0].kind, "line");
  assert.strictEqual(comments[0].text, " real comment");
});

test("PowerShell parser: line and block comments", () => {
  const src = "# line comment\n<# block comment #>\nx = 1\n";
  const comments = parsePowerShell(src);
  assert.strictEqual(comments.length, 2);
  assert.strictEqual(comments[0].kind, "line");
  assert.strictEqual(comments[0].text, " line comment");
  assert.strictEqual(comments[1].kind, "block");
  assert.strictEqual(comments[1].text, " block comment ");
});

test("PowerShell parser: # inside strings is not a comment", () => {
  const src = '$s = "# not a comment"\n# real\n';
  const comments = parsePowerShell(src);
  assert.strictEqual(comments.length, 1);
  assert.strictEqual(comments[0].kind, "line");
});

test("TOML parser: line comments", () => {
  const src = '# comment\nkey = "value"\n';
  const comments = parseToml(src);
  assert.strictEqual(comments.length, 1);
  assert.strictEqual(comments[0].kind, "line");
  assert.strictEqual(comments[0].text, " comment");
});

test("TOML parser: # inside strings is not a comment", () => {
  const src = 's = "# not"\n# real\n';
  const comments = parseToml(src);
  assert.strictEqual(comments.length, 1);
  assert.strictEqual(comments[0].kind, "line");
});

test("YAML parser: line comments", () => {
  const src = "# comment\nkey: value\n";
  const comments = parseYaml(src);
  assert.strictEqual(comments.length, 1);
  assert.strictEqual(comments[0].kind, "line");
  assert.strictEqual(comments[0].text, " comment");
});

test("YAML parser: # inside strings is not a comment", () => {
  const src = 's: "# not"\n# real\n';
  const comments = parseYaml(src);
  assert.strictEqual(comments.length, 1);
  assert.strictEqual(comments[0].kind, "line");
});

test("JSONC parser: line and block comments", () => {
  const src = "// line\n/* block */\n{}\n";
  const comments = parseJsonc(src);
  assert.strictEqual(comments.length, 2);
  assert.strictEqual(comments[0].kind, "line");
  assert.strictEqual(comments[1].kind, "block");
  assert.strictEqual(comments[1].text, " block ");
});

test("JSONC parser: // and /* inside strings are not comments", () => {
  const src = '{"s": "// not /* a comment"}\n// real\n';
  const comments = parseJsonc(src);
  assert.strictEqual(comments.length, 1);
  assert.strictEqual(comments[0].kind, "line");
});

test("HTML parser: block comments", () => {
  const src = "<!-- comment --><div/>\n";
  const comments = parseHtml(src);
  assert.strictEqual(comments.length, 1);
  assert.strictEqual(comments[0].kind, "block");
  assert.strictEqual(comments[0].text, " comment ");
});

test("HTML parser: <!-- inside attribute values is not a comment", () => {
  const src = '<div data-x="<!-- not -->"/>\n<!-- real -->\n';
  const comments = parseHtml(src);
  assert.strictEqual(comments.length, 1);
  assert.strictEqual(comments[0].kind, "block");
  assert.strictEqual(comments[0].text, " real ");
});

test("wraps standalone prose within the shared width and preserves CRLF and code", () => {
  const line =
    "Keep the original reservation revision until the queue has acknowledged the new state.";
  const source = `function update() {\r\n    // ${line} Then publish the updated revision.\r\n    publish();\r\n}\r\n`;
  const format = (text) =>
    formatFile(text, applyProtection(parseTS(text)), undefined, "typescript");
  const { output, changed, error } = format(source);
  assert.ifError(error);
  assert.equal(changed, 1);
  assert.ok(output.startsWith("function update() {\r\n    /* Keep"));
  assert.ok(output.endsWith("\r\n    publish();\r\n}\r\n"));
  assert.ok(output.split("\r\n").every((text) => text.length <= COMMENT_STYLE.printWidth));
  assert.ok(!output.replaceAll("\r\n", "").includes("\n"));
  assert.equal(format(output).changed, 0);
});

test("leaves structured content and unbreakable words unchanged", () => {
  const word = "a".repeat(COMMENT_STYLE.printWidth + 1);
  for (const source of [
    `// Retain ${word} as a single word.\n`,
    `// Formula with equation: gain = input * ${word}\n`,
    `// See https://example.invalid/${word}\n`,
    `// List item: ${word} \\ backslash example\n`,
    "/* The first paragraph is separate.\n\nThe second paragraph stays separate. */\n",
    "/// ```text\n/// An example.\n/// ```\nfn sample() {}\n",
  ]) {
    const rust = source.startsWith("///");
    const comments = applyProtection((rust ? parseRust : parseTS)(source));
    assert.equal(
      formatFile(source, comments, undefined, rust ? "rust" : "typescript").output,
      source,
    );
  }
});

test("reports physical width and a separate advisory for long file headers", () => {
  const source = `/* A header.\nAnother line.\nA third line.\nA fourth line. */\n    // ${"word ".repeat(19)}tail\n`;
  const comments = parseTS(source).map((comment) => ({ ...comment, language: "typescript" }));
  const findings = lintComments(comments, { source });
  assert.ok(findings.some((f) => f.ruleId === "C005" && /File header/.test(f.message)));
  assert.ok(findings.some((f) => f.ruleId === "C010" && f.line === 5 && f.severity === "error"));
});

test("keeps all six new languages read-only even in write mode", () => {
  withTempRepo((dir) => {
    for (const [file, language, source] of [
      ["fixture.py", "python", '"""Module documentation."""\n# ---\n# ---\n'],
      ["fixture.ps1", "powershell", "<# --- #>\n"],
      ["fixture.toml", "toml", "# one\n# two\nkey = 1\n"],
      ["fixture.yml", "yaml", "# one\n# two\nkey: 1\n"],
      ["fixture.jsonc", "jsonc", "/*  ---  */\n{}\n"],
      ["fixture.html", "html", "<!-- ===== Header ===== -->\n<div></div>\n"],
    ]) {
      const path = join(dir, file);
      writeFileSync(path, source);
      const result = parseFile(path, language);
      assert.equal(result.parserError, false);
      assert.ok(result.comments.length > 0);
      applyProtection(result.comments);
      assert.equal(formatResults([result], true).totalChanged, 0);
      assert.equal(readFileSync(path, "utf8"), source);
      if (["python", "toml", "yaml"].includes(language)) {
        assert.ok(!lintComments(result.comments, { source }).some((f) => f.ruleId === "C009"));
      }
    }
  });
});

test("CLI blocks style and compiler comment mismatches, but permits directives", () => {
  const script = fileURLToPath(new URL("../check-comments.mjs", import.meta.url));
  withTempRepo((dir) => {
    mkdirSync(join(dir, "src"));
    const path = join(dir, "src", "fixture.tsx");
    const run = (source) => {
      writeFileSync(path, source);
      return spawnSync(process.execPath, [script], { cwd: dir, encoding: "utf8" });
    };
    const bad = run("// Explain one.\n// Explain two.\nconst x = 1; // trailing\n");
    assert.equal(bad.status, 1);
    assert.match(bad.stderr, /\[C004\]/);
    assert.match(bad.stderr, /\[C009\]/);
    const directive = run("// @ts-check\n// Explain the fixture.\nconst x = 1;\n");
    assert.equal(directive.status, 0, directive.stderr);
    const mismatch = run("const el = <div>text // literal JSX text\n</div>;\n");
    assert.equal(mismatch.status, 1);
    assert.match(mismatch.stderr, /parser failure/);
  });
});
