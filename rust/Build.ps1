#Requires -Version 7.0
[CmdletBinding()]
param([switch]$Offline)

$ErrorActionPreference = 'Stop'
$target = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot 'target'))
$release = Join-Path $target 'release'
$dist = Join-Path (Split-Path -Parent $PSScriptRoot) 'dist'
$destination = Join-Path $dist 'rust'
$version = (& cargo metadata --manifest-path (Join-Path $PSScriptRoot 'Cargo.toml') --offline --locked --no-deps --format-version 1 | ConvertFrom-Json).packages | Where-Object name -eq 'lockme-host' | Select-Object -ExpandProperty version
if ($LASTEXITCODE -or $version -notmatch '^\d+\.\d+\.\d+([-a-z0-9.]+)?$') { throw 'Invalid host version.' }
$archive = Join-Path $dist "LockMe-Rust-v$version-win-x64.zip"
$panel = Join-Path $env:LOCALAPPDATA 'LockMe\BuildCache\gpui-target\release\lockme-panel.exe'
$bundle = [ordered]@{
    'lockme-host.exe' = Join-Path $release 'lockme-host.exe'
    'lockme-panel.exe' = $panel
    'GUIDE.md' = Join-Path $PSScriptRoot 'GUIDE.md'
    'Compare.ps1' = Join-Path $PSScriptRoot 'tools\Compare.ps1'
}

$previousBundle = $env:LOCKME_BUNDLE_DIR
Push-Location -LiteralPath $PSScriptRoot
try {
    $toolchain = & rustc -vV
    if ($LASTEXITCODE -or $toolchain -notcontains 'host: x86_64-pc-windows-msvc') {
        throw 'Use the x86_64-pc-windows-msvc Rust toolchain for this Windows x64 build.'
    }
    $arguments = @('build', '--release', '--locked', '--target-dir', $target)
    if ($Offline) { $arguments += '--offline' }

    # Keep lockme-platform's provider-only feature out of the desktop build.
    $env:LOCKME_BUNDLE_DIR = $null
    & cargo @arguments -p lockme-provider -p lockme-boot
    if ($LASTEXITCODE) { throw 'Building the Windows components failed.' }
    foreach ($name in 'lockme_provider.dll', 'lockme-boot.exe') {
        $component = Get-Item -LiteralPath (Join-Path $release $name)
        if ($component.PSIsContainer -or !$component.Length) { throw "Missing component $name" }
    }
    $env:LOCKME_BUNDLE_DIR = $release
    & cargo @arguments -p lockme-host
    if ($LASTEXITCODE) { throw 'Building the bundled desktop host failed.' }
    $env:LOCKME_BUNDLE_DIR = $previousBundle
    & (Join-Path $PSScriptRoot 'panel\Build.ps1') -Offline:$Offline

    # Publish an explicit allow-list. The provider and service are already
    # embedded in the host. Keep unexpected local files intact.
    New-Item -ItemType Directory -Path $destination -Force | Out-Null
    foreach ($item in Get-ChildItem -LiteralPath $destination -Force) {
        if ($item.PSIsContainer -or $item.Name -cnotin $bundle.Keys -or
            ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            throw 'Unexpected content in dist\rust. Move it aside before packaging.'
        }
    }
    $updates = [ordered]@{}
    $files = foreach ($name in $bundle.Keys) {
        $source = $bundle[$name]
        $to = Join-Path $destination $name
        $hash = (Get-FileHash -LiteralPath $source -Algorithm SHA256).Hash
        if (!(Test-Path -LiteralPath $to -PathType Leaf) -or
            $hash -ne (Get-FileHash -LiteralPath $to -Algorithm SHA256).Hash) {
            if ($name.EndsWith('.exe') -and (Get-Process -Name lockme-host,lockme-panel -ErrorAction SilentlyContinue |
                Where-Object { $_.Path -eq $to })) {
                throw 'The packaged Rust application is running. Exit it before replacing binaries.'
            }
            $updates[$to] = $source
        }
        $to
    }
    foreach ($to in $updates.Keys) {
        Copy-Item -LiteralPath $updates[$to] -Destination $to -Force
    }
    Compress-Archive -LiteralPath $files -DestinationPath $archive -Force
    $zip = [IO.Compression.ZipFile]::OpenRead($archive)
    try {
        $entries = @($zip.Entries | ForEach-Object { $_.FullName })
        if ($entries.Count -ne $bundle.Count -or
            (Compare-Object -ReferenceObject @($bundle.Keys) -DifferenceObject $entries -CaseSensitive)) {
            throw 'The packaged files do not match the release manifest.'
        }
    }
    finally {
        $zip.Dispose()
    }
    $digest = (Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash.ToLowerInvariant()
    Set-Content -LiteralPath "$archive.sha256" -Encoding ascii -Value "$digest  $([IO.Path]::GetFileName($archive))"
    Get-FileHash -LiteralPath ($files + $archive) -Algorithm SHA256 | Format-Table -AutoSize
}
finally {
    $env:LOCKME_BUNDLE_DIR = $previousBundle
    Pop-Location
}
