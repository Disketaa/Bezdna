/* Performance benchmark for the comment toolchain (read-only, no caching).
Reports median, P95 and maximum for each phase and complete CLI command,
plus peak RSS observed during in-process phases. */

import { spawnSync } from "node:child_process";
import { performance } from "node:perf_hooks";

import { readFileSync } from "node:fs";

import { discoverRepository, parseFile } from "./scanner.mjs";
import { applyProtection } from "./protection.mjs";
import { lintComments } from "./rules.mjs";
import { auditComments } from "./audit.mjs";
import { formatResults } from "./formatter.mjs";
import { groupComments } from "./config.mjs";

function scanAndProtect() {
  const results = files.map((entry) => parseFile(entry.file, entry.language));
  const comments = results.flatMap((result) => result.comments);
  applyProtection(comments);
  return { results, comments };
}

const RUNS = 10;

function stats(samples) {
  const sorted = [...samples].sort((a, b) => a - b);
  const pick = (q) => sorted[Math.min(sorted.length - 1, Math.ceil(q * sorted.length) - 1)];
  return {
    medianMs: Number(pick(0.5).toFixed(2)),
    p95Ms: Number(pick(0.95).toFixed(2)),
    maxMs: Number(Math.max(...samples).toFixed(2)),
  };
}

function measure(fn) {
  const samples = [];
  let peakRss = 0;
  for (let i = 0; i < RUNS; i++) {
    const start = performance.now();
    fn();
    samples.push(performance.now() - start);
    peakRss = Math.max(peakRss, process.memoryUsage().rss);
  }
  return { ...stats(samples), peakRssMb: Number((peakRss / 1024 / 1024).toFixed(1)) };
}

const discovery = discoverRepository();
const files = discovery.files;

const phases = {
  discovery: measure(() => discoverRepository()),
  readAndExtraction: measure(() => files.map((entry) => parseFile(entry.file, entry.language))),
  protectionAndRules: measure(() => {
    const { results } = scanAndProtect();
    return results.flatMap(({ comments, source }) => lintComments(comments, { source }));
  }),
  semanticAudit: measure(() => {
    const { results, comments } = scanAndProtect();
    const codeContext = {};
    for (const result of results) {
      codeContext[result.file] = readFileSync(result.file, "utf8");
    }
    return auditComments(comments, codeContext);
  }),
  formatterCheck: measure(() => {
    const { results } = scanAndProtect();
    return formatResults(results, false);
  }),
};

function cli(args) {
  const samples = [];
  for (let i = 0; i < RUNS; i++) {
    const start = performance.now();
    const result = spawnSync(process.execPath, args, { encoding: "utf8" });
    if (result.status !== 0 && !args.includes("audit-comments")) {
      throw new Error(`${args.join(" ")} failed with ${result.status}`);
    }
    samples.push(performance.now() - start);
  }
  return stats(samples);
}

const commands = {
  checkComments: cli(["scripts/check-comments.mjs"]),
  formatCommentsCheck: cli(["scripts/format-comments.mjs", "--check"]),
  auditComments: cli(["scripts/audit-comments.mjs", "--json"]),
};

const comments = files.flatMap((entry) => parseFile(entry.file, entry.language).comments);
const blocks = groupComments(comments);

console.log(
  JSON.stringify(
    {
      runs: RUNS,
      scope: {
        files: files.length,
        sourceBytes: discovery.sourceBytes,
        comments: comments.length,
        logicalBlocks: blocks.length,
      },
      phases,
      commands,
    },
    null,
    2,
  ),
);
