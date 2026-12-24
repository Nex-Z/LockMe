[CmdletBinding()]
param([switch]$Test, [switch]$EnrolledOnly)
$ErrorActionPreference = 'Stop'
& (Join-Path $PSScriptRoot 'Prepare-Headers.ps1')
Push-Location (Split-Path $PSScriptRoot -Parent)
try {
    $options = @('-std=c++17','-DUNICODE','-D_UNICODE','-D_WIN32_WINNT=0x0A00','-Inative/obj',
                 '-Wall','-Wextra','-Werror','-O2','-fno-rtti','-fno-exceptions','-static',
                 '-Wl,--dynamicbase,--nxcompat,--high-entropy-va,--no-insert-timestamp')
    $libraries = @('-lcredui','-luser32','-lole32','-ladvapi32','-lsecur32','-lwtsapi32','-lnetapi32','-lbcrypt','-luuid')
    if ((& g++.exe -dumpmachine) -ne 'x86_64-w64-mingw32') { throw 'Expected x64 MinGW-w64.' }
    if (!$EnrolledOnly) {
        & g++.exe @options -shared native/Provider.cpp -o native/obj/LockMe.SignIn.dll -s @libraries
        if ($LASTEXITCODE -ne 0) { throw 'Provider build failed.' }
    }
    & g++.exe @options -DLOCKME_SAVED -shared native/Provider.cpp -o native/obj/LockMe.Enrolled.dll -s @libraries -lcrypt32
    if ($LASTEXITCODE -ne 0) { throw 'Persistent provider build failed.' }
    if ($Test) {
        & g++.exe @options -DLOCKME_SAVED native/Checks.cpp -o native/obj/EnrolledChecks.exe @libraries -lcrypt32
        if ($LASTEXITCODE -ne 0) { throw 'Enrolled check build failed.' }
        & .\native\obj\EnrolledChecks.exe
        if ($LASTEXITCODE -ne 0) { throw 'Enrolled offline provider checks failed.' }
        & g++.exe @options native/Checks.cpp -o native/obj/Checks.exe @libraries
        if ($LASTEXITCODE -ne 0) { throw 'Check build failed.' }
        & .\native\obj\Checks.exe
        if ($LASTEXITCODE -eq 2) { Write-Warning 'Unable to match the local Windows console account.' }
        elseif ($LASTEXITCODE -ne 0) { throw 'Offline provider checks failed.' }
    }
}
finally { Pop-Location }
