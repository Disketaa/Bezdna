import { execSync } from "node:child_process";

const mode = process.argv.includes("--quick")
  ? "quick"
  : process.argv.includes("--simulation")
    ? "simulation"
    : process.argv.includes("--full")
      ? "full"
      : "check";

const quickStages = [
  { name: "format:check", cmd: "node scripts/format.mjs --check" },
  { name: "typecheck", cmd: "npx tsc --noEmit" },
  { name: "test:ui-rules", cmd: "node --test scripts/tests/ui.test.mjs" },
  { name: "lint:js", cmd: "npx oxlint src scripts bench update vite.config.ts" },
  {
    name: "lint:css",
    cmd: 'node scripts/check-ui.mjs && node scripts/check-tokens.mjs && npx stylelint "src/**/*.css"',
  },
];

const checkStages = [
  ...quickStages,
  { name: "check:comments", cmd: "node scripts/check-comments.mjs" },
  { name: "check:translations", cmd: "node scripts/check-translations.mjs" },
  { name: "check:tooltips", cmd: "node scripts/check-tooltips.mjs" },
  {
    name: "lint:rust",
    cmd: "cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings",
  },
  { name: "lint:aux:strict", cmd: "node scripts/lint-aux.mjs --strict" },
  { name: "test:frontend", cmd: 'node --test "src/**/*.test.mjs"' },
  { name: "test:comments", cmd: "node --test scripts/tests/comments.test.mjs" },
  {
    name: "test:rust",
    cmd: "cargo test --manifest-path src-tauri/Cargo.toml -- --skip evaluation::",
  },
  { name: "test:python", cmd: "python -m unittest discover -s bench/trace" },
  { name: "build:frontend", cmd: "npx vite build" },
];

const simulationStages = [
  {
    name: "test:simulation",
    cmd: "cargo test --manifest-path src-tauri/Cargo.toml recommendations::evaluation::",
  },
];

const stages =
  mode === "quick"
    ? quickStages
    : mode === "simulation"
      ? simulationStages
      : mode === "full"
        ? [...checkStages, ...simulationStages]
        : checkStages;

const results = [];
let failed = false;
const totalStart = performance.now();

console.log(`Running ${mode} quality gate (${stages.length} stages)...\n`);

for (const stage of stages) {
  const start = performance.now();
  console.log(`--- [${stage.name}] ---`);
  try {
    execSync(stage.cmd, { stdio: "inherit" });
    const ms = Math.round(performance.now() - start);
    results.push({ name: stage.name, status: "PASS", ms });
  } catch {
    const ms = Math.round(performance.now() - start);
    results.push({ name: stage.name, status: "FAIL", ms });
    failed = true;
    break;
  }
}

if (failed) {
  for (const stage of stages.slice(results.length)) {
    results.push({ name: stage.name, status: "SKIPPED", ms: 0 });
  }
}

const totalMs = Math.round(performance.now() - totalStart);
console.log("\n=== Quality Gate Summary ===");
for (const r of results) {
  const timing = r.status === "SKIPPED" ? "-" : `${(r.ms / 1000).toFixed(2)}s`;
  console.log(`  [${r.status.padEnd(7)}] ${r.name.padEnd(20)} ${timing}`);
}
console.log(`Total: ${(totalMs / 1000).toFixed(2)}s`);

if (failed) {
  process.exit(1);
}
