#Requires -Version 7.2
# Test only the built DLL, in a fresh process. No COM activation, registration,
# user array, callbacks, serialization, credential material or system changes.
[CmdletBinding()]
param([switch]$Probe)

$ErrorActionPreference = 'Stop'
if (-not $IsWindows) { throw 'The provider DLL requires Windows.' }
if (-not $Probe) {
    & (Join-Path $PSHOME 'pwsh.exe') -NoLogo -NoProfile -NonInteractive -File $PSCommandPath -Probe
    if ($LASTEXITCODE -ne 0) { throw "Provider test failed (child exit code $LASTEXITCODE)." }
    return
}

$dll = (Get-Item -LiteralPath (Join-Path $PSScriptRoot '..\target\release\lockme_provider.dll')).FullName
Add-Type -CompilerOptions '/unsafe' -TypeDefinition @'
using System;
using System.IO;
using System.Runtime.InteropServices;

public static unsafe class LockMeProviderTest {
    const int S_OK = 0, S_FALSE = 1;
    const int E_POINTER = unchecked((int)0x80004003);
    const int E_NOINTERFACE = unchecked((int)0x80004002);
    const int E_NOTIMPL = unchecked((int)0x80004001);
    const int E_UNEXPECTED = unchecked((int)0x8000FFFF);
    const int CLASS_E_CLASSNOTAVAILABLE = unchecked((int)0x80040111);
    const int CLASS_E_NOAGGREGATION = unchecked((int)0x80040110);

    static void Check(bool ok, string label) {
        if (!ok) throw new InvalidOperationException(label);
    }
    static void Expect(int hr, int expected, string label) {
        Check(hr == expected, $"{label}: expected 0x{expected:X8}, got 0x{hr:X8}");
    }
    // Read slots from the public COM ABI, without creating an RCW.
    static IntPtr Slot(IntPtr obj, int index) {
        Check(obj != IntPtr.Zero, "Missing COM instance");
        return Marshal.ReadIntPtr(Marshal.ReadIntPtr(obj), index * IntPtr.Size);
    }
    static uint Release(IntPtr obj) {
        return ((delegate* unmanaged[Stdcall]<IntPtr, uint>)Slot(obj, 2))(obj);
    }

    public static void Run(string path) {
        Check(Path.IsPathFullyQualified(path), "Absolute DLL path required");
        IntPtr module = NativeLibrary.Load(path);
        try {
            var get = (delegate* unmanaged[Stdcall]<Guid*, Guid*, IntPtr*, int>)
                NativeLibrary.GetExport(module, "DllGetClassObject");
            var unload = (delegate* unmanaged[Stdcall]<int>)
                NativeLibrary.GetExport(module, "DllCanUnloadNow");
            Guid cls = new Guid("ab70c413-e7d0-46f6-8898-95041b7f2641");
            Guid factoryId = new Guid("00000001-0000-0000-c000-000000000046");
            Guid providerId = new Guid("d27c3481-5a1c-45b2-8aaa-c20ebbe8229e");
            Guid wrong = Guid.Empty;
            Expect(unload(), S_OK, "initial unload");

            IntPtr result = new IntPtr(1);
            Expect(get(null, &factoryId, &result), E_POINTER, "null class");
            Check(result == IntPtr.Zero, "null class left stale output");
            Expect(get(&cls, null, &result), E_POINTER, "null interface");
            Expect(get(&cls, &factoryId, null), E_POINTER, "null output");
            result = new IntPtr(1);
            Expect(get(&wrong, &factoryId, &result), CLASS_E_CLASSNOTAVAILABLE, "unknown class");
            Check(result == IntPtr.Zero, "unknown class left stale output");
            result = new IntPtr(1);
            Expect(get(&cls, &wrong, &result), E_NOINTERFACE, "unknown factory interface");
            Check(result == IntPtr.Zero, "unknown factory interface left stale output");
            Expect(unload(), S_OK, "factory errors leaked a reference");

            IntPtr factory = IntPtr.Zero, provider = IntPtr.Zero;
            try {
                Expect(get(&cls, &factoryId, &factory), S_OK, "IClassFactory");
                Expect(unload(), S_FALSE, "factory must pin DLL");
                var create = (delegate* unmanaged[Stdcall]<IntPtr, IntPtr, Guid*, IntPtr*, int>)Slot(factory, 3);
                Expect(create(factory, factory, &providerId, &result), CLASS_E_NOAGGREGATION, "aggregation");
                Check(result == IntPtr.Zero, "aggregation returned an instance");
                Expect(create(factory, IntPtr.Zero, &wrong, &result), E_NOINTERFACE, "unknown provider interface");
                Check(result == IntPtr.Zero, "unknown interface returned an instance");
                Expect(create(factory, IntPtr.Zero, &providerId, &provider), S_OK, "ICredentialProvider");
                var refs = Release(factory);
                factory = IntPtr.Zero;
                Check(refs == 0, "factory final reference");
                Expect(unload(), S_FALSE, "provider alone must pin DLL");
                CheckEmptyProvider(provider);
            } finally {
                if (provider != IntPtr.Zero) Release(provider);
                if (factory != IntPtr.Zero) Release(factory);
            }
            Expect(unload(), S_OK, "provider release");

            // A server lock belongs to the DLL, even after the factory is released.
            foreach (int locked in new[] { 1, 0 }) {
                Expect(get(&cls, &factoryId, &factory), S_OK, "server lock factory");
                try {
                    var lockServer = (delegate* unmanaged[Stdcall]<IntPtr, int, int>)Slot(factory, 4);
                    Expect(lockServer(factory, locked), S_OK, "LockServer");
                    if (locked == 0)
                        Expect(lockServer(factory, 0), E_UNEXPECTED, "unbalanced unlock");
                } finally {
                    Release(factory);
                }
                Expect(unload(), locked == 1 ? S_FALSE : S_OK, "server lock lifetime");
            }
        } finally {
            NativeLibrary.Free(module);
        }
    }

    static void CheckEmptyProvider(IntPtr provider) {
        var usage = (delegate* unmanaged[Stdcall]<IntPtr, int, uint, int>)Slot(provider, 3);
        var count = (delegate* unmanaged[Stdcall]<IntPtr, uint*, uint*, int*, int>)Slot(provider, 9);
        const int Logon = 1, Unlock = 2, CredUI = 4;
        Expect(usage(provider, CredUI, 0), E_NOTIMPL, "unrelated usage");
        foreach (int scenario in new[] { Logon, Unlock }) {
            Expect(usage(provider, scenario, 0), S_OK, "supported usage");
            uint entries = 1, index = 0;
            int automatic = 1;
            Expect(count(provider, &entries, &index, &automatic), S_OK, "empty count");
            Check(entries == 0 && index == uint.MaxValue && automatic == 0,
                "provider should be empty without a user array");
        }
    }
}
'@
[LockMeProviderTest]::Run($dll)
"PASS  Native provider exports, COM lifetimes, empty scenarios and errors ($dll)"
