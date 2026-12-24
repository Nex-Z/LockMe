#Requires -Version 7.2
<#
.SYNOPSIS
Verify the local x64 bundle after Build.ps1. No installation, tray or service startup.
.EXAMPLE
./tools/Test-Package.ps1 -IncludeProvider
#>
[CmdletBinding()]
param([switch]$IncludeProvider)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
if (!$IsWindows -or ![Environment]::Is64BitProcess) {
    throw 'Use a 64-bit Windows PowerShell 7 process for the x64 package test.'
}

$rust = Split-Path -Parent $PSScriptRoot
$release = Join-Path $rust 'target\release'
$dist = Join-Path (Split-Path -Parent $rust) 'dist'
$folder = Join-Path $dist 'rust'
$version = (Get-Item -LiteralPath (Join-Path $folder 'lockme-host.exe')).VersionInfo.ProductVersion
if ($version -notmatch '^\d+\.\d+\.\d+([-a-z0-9.]+)?$') { throw 'Missing version resource in host.' }
if ($version -ne (Get-Item -LiteralPath (Join-Path $folder 'lockme-panel.exe')).VersionInfo.ProductVersion) { throw 'Host and panel versions differ.' }
$archive = Join-Path $dist "LockMe-Rust-v$version-win-x64.zip"
$expected = @('lockme-host.exe', 'lockme-panel.exe', 'GUIDE.md', 'Compare.ps1')

function Get-PackageFile([string]$Path) {
    $item = Get-Item -LiteralPath $Path -Force
    if ($item.PSIsContainer -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) -or !$item.Length) {
        throw "Expected a non-empty regular file for $($item.Name)."
    }
    return $item
}

# Compare streams without extracting archive entries or invoking their contents.
if (!('LockMeBundleCheck' -as [type])) {
    Add-Type -TypeDefinition @'
using System;
using System.IO;

public static class LockMeBundleCheck {
    public static bool Same(Stream input, byte[] expected) {
        byte[] buffer = new byte[65536];
        int pos = 0;
        while (pos < expected.Length) {
            int n = input.Read(buffer, 0, Math.Min(buffer.Length, expected.Length - pos));
            if (n == 0 || !buffer.AsSpan(0, n).SequenceEqual(expected.AsSpan(pos, n))) return false;
            pos += n;
        }
        return input.ReadByte() == -1;
    }
    public static bool Embedded(byte[] image, byte[] component) {
        return component.Length > 0 && image.AsSpan().IndexOf(component.AsSpan()) >= 0;
    }
}
'@
}

$names = @(Get-ChildItem -LiteralPath $folder -Force | ForEach-Object { $_.Name })
if ($names.Count -ne $expected.Count -or (Compare-Object $expected $names -CaseSensitive)) {
    throw 'Unexpected release directory contents.'
}
$bundle = Get-PackageFile $archive
$digest = (Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash.ToLowerInvariant()
if ((Get-Content -LiteralPath (Get-PackageFile "$archive.sha256").FullName -Raw).Trim() -cne "$digest  $($bundle.Name)") {
    throw 'SHA-256 digest does not match this release archive.'
}
Write-Output "Verified $version ZIP SHA-256 $digest"
$zip = [IO.Compression.ZipFile]::OpenRead($bundle.FullName)
try {
    $names = @($zip.Entries | ForEach-Object { $_.FullName })
    if ($names.Count -ne $expected.Count -or (Compare-Object $expected $names -CaseSensitive)) {
        throw 'ZIP must contain exactly the four release files at its root.'
    }
    foreach ($name in $expected) {
        $file = Get-PackageFile (Join-Path $folder $name)
        $entry = $zip.GetEntry($name)
        if ($entry.Length -ne $file.Length) { throw "Length mismatch for $name." }
        $stream = $entry.Open()
        try {
            $bytes = [IO.File]::ReadAllBytes($file.FullName)
            if (![LockMeBundleCheck]::Same($stream, $bytes)) { throw "ZIP byte mismatch for $name." }
            if ($name -ceq 'lockme-host.exe') { $image = $bytes }
        }
        finally { $stream.Dispose() }
    }
}
finally { $zip.Dispose() }

$built = Get-PackageFile (Join-Path $release 'lockme-host.exe')
$stream = $built.OpenRead()
try {
    if (![LockMeBundleCheck]::Same($stream, $image)) { throw 'The packaged host differs from target\release.' }
}
finally { $stream.Dispose() }

$boot = Get-PackageFile (Join-Path $release 'lockme-boot.exe')
$provider = Get-PackageFile (Join-Path $release 'lockme_provider.dll')
foreach ($component in $boot, $provider) {
    if (![LockMeBundleCheck]::Embedded($image, [IO.File]::ReadAllBytes($component.FullName))) {
        throw "Embedded bytes do not match $($component.Name)."
    }
}
Write-Output 'Verified 4 release files and both embedded components byte for byte.'

# Use only the locally built executable, never a path supplied by the archive.
# Without arguments it must exit before its SCM dispatch or any radio access.
$child = Start-Process -FilePath $boot.FullName -WorkingDirectory $release -WindowStyle Hidden -Wait -PassThru
try {
    if ($child.ExitCode -ne 87) { throw "Unexpected boot program exit code $($child.ExitCode)." }
    Write-Output 'Boot program rejected empty arguments with exit code 87.'
}
finally { $child.Dispose() }

if ($IncludeProvider) { & (Join-Path $PSScriptRoot 'Test-Provider.ps1') }
