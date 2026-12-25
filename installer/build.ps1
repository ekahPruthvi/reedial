param(
    [string]$Target = "x86_64-pc-windows-msvc",
    [switch]$SkipBuild
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot

$cargoToml = Get-Content (Join-Path $root "Cargo.toml") -Raw
$match = [regex]::Match($cargoToml, '(?m)^version\s*=\s*"([^"]+)"')
if (-not $match.Success) {
    throw "Cannot read the version from Cargo.toml"
}
$version = $match.Groups[1].Value

$binDir = Join-Path $root "target\$Target\release"

if (-not $SkipBuild) {
    Push-Location $root
    try {
        cargo build --release --locked --target $Target
        if ($LASTEXITCODE -ne 0) {
            throw "cargo build failed"
        }
    } finally {
        Pop-Location
    }
}

$iscc = (Get-Command iscc.exe -ErrorAction SilentlyContinue).Source
if (-not $iscc) {
    $candidates = @(
        "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe",
        "$env:ProgramFiles\Inno Setup 6\ISCC.exe"
    )
    $iscc = $candidates | Where-Object { Test-Path $_ } | Select-Object -First 1
}
if (-not $iscc) {
    throw "Inno Setup 6 not found. Install it from https://jrsoftware.org/isdl.php"
}

& $iscc "/DMyAppVersion=$version" "/DMyBinDir=$binDir" (Join-Path $PSScriptRoot "reedial.iss")
if ($LASTEXITCODE -ne 0) {
    throw "Inno Setup failed to build the installer"
}

Write-Host "Installer: $(Join-Path $PSScriptRoot 'Output\reedial-setup.exe')"
Write-Host "To uninstall: run the uninstaller from the Start Menu, or Apps > Installed apps > reedial."
