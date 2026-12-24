#Requires -Version 7.0
[CmdletBinding()]
param([switch]$Offline)
$ErrorActionPreference = 'Stop'
$dist = Join-Path (Split-Path -Parent $PSScriptRoot) 'dist'
$destination = Join-Path $dist 'rust-preview'
$target = Join-Path $PSScriptRoot 'target'
$panel = Join-Path $env:LOCALAPPDATA 'LockMe\BuildCache\gpui-target\release\lockme-panel.exe'
$toolchain = & rustc -vV
if ($LASTEXITCODE -or $toolchain -notcontains 'host: x86_64-pc-windows-msvc') {
    throw 'Use the x86_64-pc-windows-msvc Rust toolchain for the Windows x64 preview.'
}
Push-Location $PSScriptRoot
try {
    $arguments = @('build','--release','--locked','--target-dir',$target,'-p','lockme-host')
    if ($Offline) { $arguments += '--offline' }
    & cargo @arguments
    if ($LASTEXITCODE) { throw 'Host build failed' }
    & .\panel\Build.ps1 -Offline:$Offline
    $sourceFiles = @((Join-Path $target 'release\lockme-host.exe'), $panel,
        (Join-Path $PSScriptRoot 'PREVIEW.md'), (Join-Path $PSScriptRoot 'tools\Compare.ps1'))
    New-Item -ItemType Directory -Path $destination -Force | Out-Null
    $files = @()
    $updates = @{}
    foreach ($source in $sourceFiles) {
        $to = Join-Path $destination (Split-Path $source -Leaf)
        $files += $to
        if ((Test-Path -LiteralPath $to) -and
            (Get-FileHash -LiteralPath $source).Hash -eq (Get-FileHash -LiteralPath $to).Hash) { continue }
        if ($to.EndsWith('.exe') -and (Get-Process -Name lockme-host,lockme-panel -ErrorAction SilentlyContinue |
            Where-Object { $_.Path -eq $to })) {
            throw 'Close the Rust preview from its tray menu before replacing the binaries.'
        }
        $updates[$to] = $source
    }
    foreach ($to in $updates.Keys) { Copy-Item -LiteralPath $updates[$to] -Destination $to -Force }
    $archive = Join-Path $dist 'LockMe-Rust-v0.9-preview-win-x64.zip'
    Compress-Archive -LiteralPath $files -DestinationPath $archive -Force
    Get-FileHash -LiteralPath ($files + $archive) | Format-Table -AutoSize
}
finally {
    Pop-Location
}
