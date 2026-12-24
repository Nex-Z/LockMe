param([switch]$Offline)

$ErrorActionPreference = 'Stop'
$previousTarget = $env:CARGO_TARGET_DIR
$previousCompiler = $env:GPUI_FXC_PATH
$env:CARGO_TARGET_DIR = Join-Path $env:LOCALAPPDATA 'LockMe\BuildCache\gpui-target'
Push-Location $PSScriptRoot
try {
    if (!($env:GPUI_FXC_PATH) -and !(Get-Command fxc.exe -ErrorAction SilentlyContinue)) {
        $sdk = Get-ChildItem -Path "$([Environment]::GetFolderPath('ProgramFilesX86'))\Windows Kits\10\bin\*\x64\fxc.exe" -ErrorAction SilentlyContinue | Sort-Object FullName -Descending | Select-Object -First 1
        if ($sdk) { $env:GPUI_FXC_PATH = $sdk.FullName }
        else {
            New-Item -ItemType Directory -Path $env:CARGO_TARGET_DIR -Force | Out-Null
            $env:GPUI_FXC_PATH = Join-Path $env:CARGO_TARGET_DIR 'compile-hlsl.exe'
            & g++.exe -std=c++17 -O2 -static .\tools\compile-hlsl.cpp -o $env:GPUI_FXC_PATH -ld3dcompiler_47
            if ($LASTEXITCODE) { throw 'HLSL compiler build failed' }
        }
    }
    $arguments = @('build', '--release', '--locked', '-j', '4')
    if ($Offline) { $arguments += '--offline' }
    & cargo @arguments
    if ($LASTEXITCODE) { throw 'Panel build failed' }
}
finally {
    $env:CARGO_TARGET_DIR = $previousTarget
    $env:GPUI_FXC_PATH = $previousCompiler
    Pop-Location
}
