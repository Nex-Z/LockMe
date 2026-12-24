using System.Buffers.Binary;
using System.ComponentModel;
using System.Runtime.InteropServices;
using System.Security;
using System.Security.Cryptography;
using System.Security.Principal;
using LockMe;

internal static class UnlockSessionTests
{
    private static void Require(bool passed, [System.Runtime.CompilerServices.CallerLineNumber] int line = 0)
    {
        if (!passed) throw new InvalidOperationException($"Session safety check failed at {line}");
    }

    internal static void Run()
    {
        foreach (bool? hint in new bool?[] { null, false, true })
        {
            Require(new AccountCompatibility(WindowsAccountKind.Microsoft, hint).CanTryPassword == (hint == false));
            Require(new AccountCompatibility(WindowsAccountKind.Local, hint).CanTryPassword);
            Require(!new AccountCompatibility(WindowsAccountKind.Organization, hint).CanTryPassword);
            Require(!new AccountCompatibility(WindowsAccountKind.Unknown, hint).CanTryPassword);
        }
        // Only synthetic names, keys, test sections and characters. No attempt
        // to connect to a real sign-in provider or perform authentication.
        using var dummy = new SecureString();
        for (int i = 0; i < 80; ++i) dummy.AppendChar((char)(0x4000 + i));
        using var pair = new RSACng(2048);
        byte[] key = pair.Key.Export(CngKeyBlobFormat.GenericPublicBlob);
        Require(key.Length is >= 280 and <= 320);
        byte[] sealedData = UnlockSession.Seal(key, dummy, 73, 64631234L);
        Require(sealedData.Length == 256);
        byte[] content = pair.Decrypt(sealedData, RSAEncryptionPadding.OaepSHA256);
        Require(content.Length == 176 && BinaryPrimitives.ReadInt64LittleEndian(content) == 64631234L);
        Require(BinaryPrimitives.ReadInt32LittleEndian(content.AsSpan(8)) == 73);
        Require(BinaryPrimitives.ReadInt32LittleEndian(content.AsSpan(12)) == 80);
        for (int i = 0; i < 80; ++i)
            Require(BinaryPrimitives.ReadInt16LittleEndian(content.AsSpan(16 + i * 2)) == 0x4000 + i);
        CryptographicOperations.ZeroMemory(content);
        using var user = WindowsIdentity.GetCurrent();
        string sid = user.User!.Value;
        string name = @"Local\LockMe.Check." + Guid.NewGuid().ToString("N");
        using (var local = LocalSection.Create(name, sid, 32))
        {
            Marshal.WriteInt32(local.Address, 1234);
            Require(Marshal.ReadInt32(local.Address) == 1234);
            bool refused = false;
            try { using var duplicate = LocalSection.Create(name, sid, 32); }
            catch (Win32Exception) { refused = true; }
            Require(refused && Marshal.ReadInt32(local.Address) == 1234);
            if (!user.IsSystem)
            {
                // The application is never permitted to offer its own key.
                try { using var wrongOwner = LocalSection.OpenSystem(name, 32); Require(wrongOwner == null); }
                catch (UnauthorizedAccessException) { }
            }
        }
        using var gone = LocalSection.OpenSystem(name, 32);
        Require(gone == null);
        Console.WriteLine("PASS  sign-in opt-in, session permissions and synthetic envelope checks");
    }
}
