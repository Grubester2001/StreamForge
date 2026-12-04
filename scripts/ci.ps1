# Runs the jobs in .github/workflows/ci.yml on this machine: the Windows jobs
# natively, the Linux job inside WSL. Stops at the first failing step.
#
# Usage (from the repository root):
#   pwsh scripts/ci.ps1               # everything
#   pwsh scripts/ci.ps1 -SkipSlow     # skip the benchmarks and the Rust 1.90 check
#   pwsh scripts/ci.ps1 -SkipLinux    # Windows jobs only
#
# The Linux job needs a WSL distribution (default "Ubuntu", see -Distro) with
# Rust and the system libraries listed in ci.yml installed.

param(
    [switch]$SkipSlow,
    [switch]$SkipLinux,
    [string]$Distro = 'Ubuntu'
)

$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)

# Runs one step and stops the script if it fails. Native programs do not throw
# in PowerShell, so the exit code is checked by hand.
function Invoke-Step([string]$Name, [scriptblock]$Command) {
    Write-Host "==> $Name" -ForegroundColor Cyan
    & $Command
    if ($LASTEXITCODE -ne 0) {
        Write-Host "FAILED: $Name (exit code $LASTEXITCODE)" -ForegroundColor Red
        exit $LASTEXITCODE
    }
}

Invoke-Step 'Formatting' { cargo fmt --check }
Invoke-Step 'Clippy' { cargo clippy --all-targets --locked -- -D warnings }
Invoke-Step 'Tests' { cargo test --locked }
Invoke-Step 'Docs' {
    $env:RUSTDOCFLAGS = '-D warnings'
    cargo doc --no-deps --locked
    Remove-Item Env:RUSTDOCFLAGS
}

if (-not $SkipSlow) {
    Invoke-Step 'Benchmarks' { cargo bench --locked --bench playlists --bench blocklist }
    Invoke-Step 'Minimum Rust version (1.90)' {
        rustup toolchain install 1.90 --profile minimal --no-self-update
        # A separate target directory, so the old compiler does not throw away
        # the build cache of the current one.
        cargo +1.90 check --all-targets --locked --target-dir target/msrv
    }
}

if (-not $SkipLinux) {
    # Linux keeps its build output in its own file system: building in the
    # shared target/ would mix Windows and Linux artifacts and is much slower
    # through /mnt/c.
    $linux = 'export CARGO_TARGET_DIR="$HOME/.cache/streamforge-target" && ' +
        'cargo clippy --all-targets --locked -- -D warnings && cargo test --locked && ' +
        'RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --locked'
    Invoke-Step "Linux ($Distro): clippy, tests and docs" {
        # `--exec` hands the arguments to bash as they are. With `--` instead,
        # WSL runs them through another shell first, which drops the quoting.
        wsl.exe -d $Distro --cd $PWD.Path --exec bash -lc $linux
    }
}

Write-Host 'All CI steps passed.' -ForegroundColor Green
