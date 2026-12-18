<#
Build a signed Retro Shell release.

  scripts\release.ps1 -Version 0.2.0              # build + sign into dist\v0.2.0
  scripts\release.ps1 -Version 0.2.0 -Publish     # ...then commit, tag, push and create the GitHub release

Needs the release key at %USERPROFILE%\.retro-shell\release.key (made once with
`retro-shell.exe --release-keygen`; back it up: without it no update can reach
installed copies). -Publish needs the GitHub CLI (gh) signed in.
#>
param(
    [Parameter(Mandatory)][ValidatePattern('^\d+\.\d+\.\d+$')][string]$Version,
    [string]$Notes = "",
    [switch]$Publish
)
$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)

if (git status --porcelain) { throw "Commit or stash your changes first (git status is not clean)." }
$repo = (Select-String src\update.rs -Pattern 'pub const REPO: &str = "([^"]+)"').Matches[0].Groups[1].Value

# version in Cargo.toml ([package] is the first 'version =' line)
$toml = Get-Content Cargo.toml -Raw
$toml = ([regex]'(?m)^version = "[^"]*"').Replace($toml, "version = `"$Version`"", 1)  # [package] only
Set-Content Cargo.toml $toml -NoNewline

# own build folder: target\release may hold a running copy of the shell
$env:CARGO_TARGET_DIR = (Join-Path (Get-Location) "target\dist-build")
cargo test --quiet
if ($LASTEXITCODE) { throw "tests failed" }
cargo build --release
if ($LASTEXITCODE) { throw "build failed" }

$dist = "dist\v$Version"
New-Item -ItemType Directory -Force $dist | Out-Null
$exe = "$dist\retro-shell.exe"
$built = "$env:CARGO_TARGET_DIR\release\retro-shell.exe"
Copy-Item $built $exe -Force
Copy-Item $built "$dist\RetroShell-Setup-$Version.exe" -Force

# sign, then check the signature with the same build (its built-in public key)
$p = Start-Process $built -ArgumentList "--release-sign", $exe, $Version -Wait -PassThru -NoNewWindow
if ($p.ExitCode -or -not (Test-Path "$exe.sig")) { throw "signing failed (is the release key present and matching?)" }
$p = Start-Process $built -ArgumentList "--release-verify", $exe, $Version -Wait -PassThru -NoNewWindow
if ($p.ExitCode) { throw "signature check failed" }

Get-ChildItem $dist -File | Where-Object Name -ne 'SHA256SUMS.txt' | ForEach-Object {
    "{0}  {1}" -f (Get-FileHash $_.FullName -Algorithm SHA256).Hash.ToLower(), $_.Name
} | Set-Content "$dist\SHA256SUMS.txt"

Write-Host "Built and signed Retro Shell $Version in $dist"
Get-ChildItem $dist | Format-Table Name, Length

if (-not $Publish) {
    git checkout -- Cargo.toml Cargo.lock 2>$null
    Write-Host "Not published (no -Publish). Cargo.toml left unchanged."
    return
}

git add Cargo.toml Cargo.lock
if (git status --porcelain) { git commit -m "Release v$Version" }
git tag "v$Version"
git push origin HEAD
git push origin "v$Version"
if (-not $Notes) { $Notes = "Retro Shell $Version. Download RetroShell-Setup-$Version.exe and open it to install or update. Installed copies update themselves from Settings." }
gh release create "v$Version" --repo $repo --title "Retro Shell $Version" --notes $Notes `
    "$dist\RetroShell-Setup-$Version.exe" "$exe" "$exe.sig" "$dist\SHA256SUMS.txt"
Write-Host "Published: https://github.com/$repo/releases/tag/v$Version"
