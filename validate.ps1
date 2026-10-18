# validate.ps1 - the gates, in one place (CI and local runs call this same script).
#
# Usage:
#   .\validate.ps1                # quick - the whole workspace test suite
#   .\validate.ps1 -Mode lint     # rustfmt, PowerShell parse, cargo-deny, cargo-audit (no compile)
#   .\validate.ps1 -Mode full     # + clippy (-D warnings), release build, linux cross-check
#   .\validate.ps1 -Locked        # add --locked (CI always does)
#
# The suite cannot reach real hardware: n2-transport denies hardware under cfg(test) and the
# n2-testkit phantom bus is the only device source tests get.

[CmdletBinding()]
param(
    [ValidateSet('quick', 'lint', 'full')]
    [string]$Mode = 'quick',
    [switch]$Locked
)

$ErrorActionPreference = 'Stop'
$RepoRoot = Split-Path -Parent $MyInvocation.MyCommand.Path
Push-Location $RepoRoot

if ($env:CI) { $Locked = $true }

# Leave the desk usable: keep one core free unless CI or the caller says otherwise.
if (-not $env:CI -and -not $env:CARGO_BUILD_JOBS) {
    $env:CARGO_BUILD_JOBS = [Math]::Max(1, [Environment]::ProcessorCount - 1)
}

# Plain assignment on purpose: an `if` expression unrolls a one-element array into a string.
$lock = @()
if ($Locked) { $lock = @('--locked') }

$script:Failures = @()
$script:Advisories = @()

function Write-Step($msg) { Write-Host "`n==> $msg" -ForegroundColor Cyan }

# A gate: if it fails the run fails, but every gate still runs so one invocation reports all.
function Invoke-Gate($name, [scriptblock]$body) {
    Write-Step $name
    $prev = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'   # cargo writes progress to stderr
    try { & $body } finally { $ErrorActionPreference = $prev }
    if ($LASTEXITCODE -ne 0) {
        $script:Failures += $name
        Write-Host "FAILED: $name" -ForegroundColor Red
    }
}

# Advisory: reported, never fatal.
function Invoke-Advisory($name, [scriptblock]$body) {
    Write-Step "$name (advisory)"
    $prev = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    try { & $body } finally { $ErrorActionPreference = $prev }
    if ($LASTEXITCODE -ne 0) {
        $script:Advisories += $name
        Write-Host "advisory: $name reports findings (not a failure)" -ForegroundColor Yellow
    }
    $global:LASTEXITCODE = 0
}

Write-Host "neuron2 validate - mode: $Mode" -ForegroundColor White

if ($Mode -eq 'lint') {
    Invoke-Advisory 'rustfmt' { cargo fmt --all --check }
    Invoke-Gate 'parse PowerShell scripts' {
        $bad = 0
        foreach ($f in (git ls-files '*.ps1')) {
            $errs = $null
            [void][System.Management.Automation.Language.Parser]::ParseFile((Resolve-Path $f).Path, [ref]$null, [ref]$errs)
            foreach ($e in $errs) { Write-Host "${f}:$($e.Extent.StartLineNumber): $($e.Message)"; $bad++ }
        }
        $global:LASTEXITCODE = [int]($bad -gt 0)
    }
    if (Get-Command cargo-deny -ErrorAction SilentlyContinue) {
        Invoke-Gate 'cargo deny' { cargo deny check }
    } else {
        Write-Host "skipped: cargo deny (cargo install cargo-deny)" -ForegroundColor DarkGray
    }
    if (Get-Command cargo-audit -ErrorAction SilentlyContinue) {
        Invoke-Gate 'cargo audit' { cargo audit --deny warnings }
    } else {
        Write-Host "skipped: cargo audit (cargo install cargo-audit)" -ForegroundColor DarkGray
    }
}

if ($Mode -in @('quick', 'full')) {
    Invoke-Gate 'test' { cargo test --workspace @lock }
}

if ($Mode -eq 'full') {
    Invoke-Gate 'clippy' { cargo clippy --workspace --all-targets @lock -- -D warnings }
    Invoke-Gate 'release build' { cargo build --workspace --release @lock }
    # The Linux backend (hidraw, libc) cannot run on a Windows host, but it must still compile.
    if (Get-Command rustup -ErrorAction SilentlyContinue) {
        Invoke-Gate 'cross-check linux' {
            rustup target add x86_64-unknown-linux-gnu
            cargo check --workspace --all-targets --target x86_64-unknown-linux-gnu @lock
        }
    }
}

Pop-Location

Write-Host ""
if ($script:Advisories.Count -gt 0) {
    Write-Host "advisories (not gates): $($script:Advisories -join ', ')" -ForegroundColor Yellow
}
if ($script:Failures.Count -gt 0) {
    Write-Host "FAILED: $($script:Failures -join ', ')" -ForegroundColor Red
    exit 1
}
Write-Host "all gates green ($Mode)" -ForegroundColor Green
exit 0
