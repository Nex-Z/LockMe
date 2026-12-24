[CmdletBinding()]
param([switch]$Test)
$ErrorActionPreference = 'Stop'
$project = Join-Path $PSScriptRoot 'LockMe.Boot.csproj'
$output = Join-Path $PSScriptRoot 'bin\publish'
if ($Test) {
    & dotnet run --project (Join-Path $PSScriptRoot 'tests\LockMe.Boot.Tests.csproj') -c Release
    if ($LASTEXITCODE -ne 0) { throw 'Boot checks failed.' }
}
& dotnet publish $project -c Release -o $output
if ($LASTEXITCODE -ne 0) { throw 'Boot service build failed.' }
$binary = Join-Path $output 'LockMe.Boot.exe'
if ($Test) {
    # Only the invalid-argument branch. It cannot install, start a service or access a radio.
    & $binary --verify-invalid-argument
    if ($LASTEXITCODE -ne 87) { throw 'Invalid command must fail closed.' }
    $global:LASTEXITCODE = 0
}
Get-FileHash -Algorithm SHA256 -LiteralPath $binary
