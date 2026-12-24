# Generate a build-only MinGW-w64 header from Microsoft's published SDK metadata.
# Run with: & .\native\Prepare-Headers.ps1
[CmdletBinding()]
param()

$ErrorActionPreference = 'Stop'
$uri = 'https://raw.githubusercontent.com/microsoft/win32metadata/d6d7983138d82991cdaf76f855dc0ab3b70bb8a5/generation/WinSDK/RecompiledIdlHeaders/um/credentialprovider.h'
$expected = '20268C25047AF0DF4D251D4CC373EE6EE6185167C4D3B2B4CB72A0ABA98134FE'
$obj = Join-Path $PSScriptRoot 'obj'
$original = Join-Path $obj 'credentialprovider.original.h'
$output = Join-Path $obj 'credentialprovider.h'
[void][IO.Directory]::CreateDirectory($obj)

$cached = [IO.File]::Exists($original)
if ($cached) {
    $bytes = [IO.File]::ReadAllBytes($original)
} else {
    Add-Type -AssemblyName System.Net.Http
    $client = [Net.Http.HttpClient]::new()
    try {
        $client.Timeout = [TimeSpan]::FromSeconds(45)
        $bytes = $client.GetByteArrayAsync($uri).GetAwaiter().GetResult()
    } finally { $client.Dispose() }
}

# Verify the exact bytes used below, including when an offline cache is present.
$sha = [Security.Cryptography.SHA256]::Create()
try {
    $actual = [BitConverter]::ToString($sha.ComputeHash($bytes)).Replace('-', '')
} finally { $sha.Dispose() }
if ($actual -ne $expected) {
    throw "Unrecognized credentialprovider.h SHA-256 ($actual). Expected $expected. Header generation stopped."
}
if (-not $cached) { [IO.File]::WriteAllBytes($original, $bytes) }

$utf8 = [Text.UTF8Encoding]::new($false, $true)
$header = $utf8.GetString($bytes)
# Use only local COM declarations. MinGW 8.1 ships RPCNDR 475 and has
# the shell interfaces in shobjidl.h. No RPC proxies or stubs are built.
$header = $header.Replace('#define __REQUIRED_RPCNDR_H_VERSION__ 500', '#define __REQUIRED_RPCNDR_H_VERSION__ 475')
$header = $header.Replace('#include "shobjidl_core.h"', '#include <shobjidl.h>')
$header = $header.Replace('#pragma region Desktop Family', '').Replace('#pragma endregion', '')
$header = $header -replace '(?m)^extern RPC_IF_HANDLE __MIDL_itf_credentialprovider_[^;]+;', ''
$header = $header -replace '(?s)/\* Additional Prototypes for ALL interfaces \*/.*?/\* end of Additional Prototypes \*/', ''
[IO.File]::WriteAllText($output, $header, $utf8)
