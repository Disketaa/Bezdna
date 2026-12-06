import { execFileSync } from "node:child_process";

const PINNED_VERSIONS = { ruff: "0.11.2", pssa: "1.23.0" };

const PS_FILES = [
  "bench/cpu/cpu-sample.ps1",
  "bench/network/wifi-sample.ps1",
  "bench/test_mb_lang.ps1",
  "bench/ui/launch-ui-benchmark.ps1",
  "bench/ui/window-state.ps1",
];

const strict = process.argv.includes("--strict");

function hasCommand(cmd) {
  try {
    const checker = process.platform === "win32" ? "where" : "which";
    execFileSync(checker, [cmd], { stdio: "ignore" });
    return true;
  } catch {
    return false;
  }
}

let failed = false;

console.log("=== Python (Ruff) ===");
if (hasCommand("ruff")) {
  try {
    const versionOut = execFileSync("ruff", ["--version"], { encoding: "utf8" }).trim();
    const version = versionOut.split(/\s+/)[1] ?? "";
    if (strict && version !== PINNED_VERSIONS.ruff) {
      console.error(
        `FAIL: ruff version ${version || "unknown"} does not match pinned ${PINNED_VERSIONS.ruff}`,
      );
      failed = true;
    } else {
      execFileSync("ruff", ["check", "bench/trace/analyze.py", "bench/trace/test_analyze.py"], {
        stdio: "inherit",
      });
      console.log(`PASS: ruff ${version}`);
    }
  } catch {
    console.error("FAIL: ruff check failed");
    failed = true;
  }
} else if (strict) {
  console.error(`FAIL: ruff not installed (required in --strict; pinned ${PINNED_VERSIONS.ruff})`);
  failed = true;
} else {
  console.log(
    `SKIPPED: ruff not installed (optional; pinned ${PINNED_VERSIONS.ruff}).\n` +
      `  Windows: winget install astral-sh.ruff --version ${PINNED_VERSIONS.ruff}\n` +
      `  Linux:   pipx install ruff==${PINNED_VERSIONS.ruff}`,
  );
}

console.log("\n=== PowerShell (PSScriptAnalyzer) ===");
const psCmd = hasCommand("pwsh") ? "pwsh" : hasCommand("powershell") ? "powershell" : null;
if (psCmd) {
  const script = `
    $strict = $${strict}
    $pinned = '${PINNED_VERSIONS.pssa}'
    $mod = Get-Module -ListAvailable PSScriptAnalyzer | Sort-Object Version -Descending | Select-Object -First 1
    if (-not $mod) {
      if ($strict) {
        Write-Error "FAIL: PSScriptAnalyzer not installed (required in --strict; pinned $pinned)."
        exit 1
      }
      Write-Host "SKIPPED: PSScriptAnalyzer not installed (optional; pinned $pinned)."
      Write-Host "  Windows/Linux (pwsh): Install-Module -Name PSScriptAnalyzer -RequiredVersion $pinned -Scope CurrentUser"
      exit 0
    }
    if ($strict -and $mod.Version.ToString() -ne $pinned) {
      Write-Error "FAIL: PSScriptAnalyzer version $($mod.Version) does not match pinned $pinned."
      exit 1
    }
    $files = @(${PS_FILES.map((f) => `'${f}'`).join(", ")})
    $results = foreach ($f in $files) {
      Invoke-ScriptAnalyzer -Path $f -Settings PSScriptAnalyzerSettings.psd1 -Severity Error,Warning
    }
    if ($results) {
      $results | Format-Table ScriptName, Line, RuleName, Severity, Message -AutoSize
      Write-Host "FAIL: PSScriptAnalyzer found $($results.Count) issue(s)."
      exit 1
    }
    Write-Host "PASS: PSScriptAnalyzer $($mod.Version) ($($files.Count) files)."
  `;
  try {
    execFileSync(psCmd, ["-NoProfile", "-Command", script], { stdio: "inherit" });
  } catch {
    failed = true;
  }
} else if (strict) {
  console.error("FAIL: PowerShell (pwsh/powershell) not found (required in --strict).");
  failed = true;
} else {
  console.log("SKIPPED: PowerShell (pwsh/powershell) not found.");
}

if (failed) {
  process.exit(1);
}
