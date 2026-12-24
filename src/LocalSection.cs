using System.ComponentModel;
using System.Runtime.InteropServices;
using System.Security.Principal;
using Microsoft.Win32.SafeHandles;

namespace LockMe;

// Session-local, page-file backed sections. Each writer creates its own
// section with a non-inherited ACL. Never write to pre-existing objects.
internal sealed class LocalSection : IDisposable
{
    private const uint ReadOnlyView = 4, WriteView = 2, ReadControl = 0x20000;
    private readonly SafeFileHandle _handle;
    private nint _address;
    public nint Address => _address != 0 ? _address : throw new ObjectDisposedException(nameof(LocalSection));

    private LocalSection(SafeFileHandle handle, uint access, int size)
    {
        _handle = handle;
        _address = MapViewOfFile(handle, access, 0, 0, (nuint)size);
        if (_address == 0) throw new Win32Exception();
    }

    public static LocalSection Create(string name, string sid, int size)
    {
        // Only SYSTEM can open new views for reading. Owner Rights restricts
        // the implicit owner permissions to read-control.
        string acl = $"O:{sid}D:P(A;;GR;;;SY)(A;;RC;;;OW)";
        if (!ConvertStringSecurityDescriptorToSecurityDescriptorW(acl, 1, out var sd, out _))
            throw new Win32Exception();
        try
        {
            var security = new Attributes { Size = Marshal.SizeOf<Attributes>(), Descriptor = sd };
            var h = CreateFileMappingW(-1, ref security, 4, 0, size, name);
            int error = Marshal.GetLastWin32Error();
            try
            {
                if (h.IsInvalid || error == 183) throw new Win32Exception(error);
                return new LocalSection(h, WriteView, size);
            }
            catch { h.Dispose(); throw; }
        }
        finally { LocalFree(sd); }
    }

    // The provider publishes only a public key and a small status word.
    // Reject spoofed sections instead of accepting keys from other users.
    public static LocalSection? OpenSystem(string name, int size)
    {
        var file = OpenFileMappingW(ReadOnlyView | ReadControl, false, name);
        if (file.IsInvalid) { file.Dispose(); return null; }
        try
        {
            uint code = GetSecurityInfo(file, 6, 1, out var owner, 0, 0, 0, out var sd);
            if (code != 0) throw new Win32Exception((int)code);
            try
            {
                if (owner == 0 || !new SecurityIdentifier(owner).IsWellKnown(WellKnownSidType.LocalSystemSid))
                    throw new UnauthorizedAccessException();
            }
            finally { LocalFree(sd); }
            return new LocalSection(file, ReadOnlyView, size);
        }
        catch { file.Dispose(); throw; }
    }

    public void Dispose()
    {
        if (_address != 0) UnmapViewOfFile(_address);
        _address = 0;
        _handle.Dispose();
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct Attributes { internal int Size; internal nint Descriptor; internal int Inherit; }
    [DllImport("kernel32.dll", ExactSpelling = true, CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern SafeFileHandle CreateFileMappingW(nint file, ref Attributes sa, uint protect,
        int high, int low, string name);
    [DllImport("kernel32.dll", ExactSpelling = true, CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern SafeFileHandle OpenFileMappingW(uint access, bool inherit, string name);
    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern nint MapViewOfFile(SafeFileHandle handle, uint flags, int high, int low, nuint size);
    [DllImport("kernel32.dll")] private static extern bool UnmapViewOfFile(nint view);
    [DllImport("kernel32.dll")] private static extern nint LocalFree(nint data);
    [DllImport("advapi32.dll", SetLastError = true, CharSet = CharSet.Unicode, ExactSpelling = true)]
    private static extern bool ConvertStringSecurityDescriptorToSecurityDescriptorW(string descriptor, int revision,
        out nint sd, out uint bytes);
    [DllImport("advapi32.dll")]
    private static extern uint GetSecurityInfo(SafeFileHandle handle, int type, int securityInfo, out nint owner,
        nint group, nint acl, nint audit, out nint descriptor);
}
