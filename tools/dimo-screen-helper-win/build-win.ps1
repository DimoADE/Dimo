# Build Windows dimo-screen-helper.exe and copy it into electron/resources/bin/
$ErrorActionPreference = "Stop"

Push-Location $PSScriptRoot
try {
    cargo build --release
    $src = Join-Path $PSScriptRoot "target\release\dimo-screen-helper.exe"
    $destDir = Join-Path $PSScriptRoot "..\..\electron\resources\bin"
    New-Item -ItemType Directory -Force -Path $destDir | Out-Null
    Copy-Item -Force $src (Join-Path $destDir "dimo-screen-helper.exe")
    Write-Host "Built and copied dimo-screen-helper.exe to $destDir"
} finally {
    Pop-Location
}
