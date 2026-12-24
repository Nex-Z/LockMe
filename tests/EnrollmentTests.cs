using System.Security;
using System.Security.AccessControl;
using System.Security.Cryptography;
using System.Security.Principal;
using System.Runtime.InteropServices;
using LockMe;

internal static class EnrollmentTests
{
    public static void Run()
    {
        int checks = 0;
        void Check(bool ok, string info)
        {
            if (!ok) throw new InvalidOperationException(info);
            checks++;
        }
        const ulong key = 0x112233445566;
        var device = Device.Merge([new(key, "测试手机", true, true, false, null)], [])[0];
        using (var setup = new BootTarget(device, new Policy(Threshold: -61)))
        {
            var request = Enrollment.ReadRequest(setup.Nonce);
            Check(request.Ids.SequenceEqual(BootTarget.Ids(device)) && request.Rules.Threshold == -61 &&
                request.Owner == Enrollment.UserSid(), "Setup transport and owner check");
        }
        using (var invalid = new BootTarget(device, new Policy(Threshold: -101)))
        {
            try { Enrollment.ReadRequest(invalid.Nonce); Check(false, "Invalid request accepted"); }
            catch (System.IO.InvalidDataException) { checks++; }
        }
        string owner = "S-1-5-21-10-20-30-1001";
        var msa = new AccountCompatibility(WindowsAccountKind.Microsoft, false);
        var local = new AccountCompatibility(WindowsAccountKind.Local, null);
        var info = new ApprovalInfo(owner, DesktopSettings.Id(key), (int)msa.Kind, 1, true, 0, 0);
        Check(info.Matches(owner, key, msa), "Explicit personal account");
        Check(!info.Matches(owner, key + 1, msa), "Wrong device");
        Check(!info.Matches(owner + "1", key, msa), "Wrong local owner");
        Check(!info.Matches(owner, key, local), "Changed account type");
        Check(!info.Matches(owner, key, msa with { HelloOnlyHint = true }), "Hello only");
        Check(!info.Matches(owner, key, msa with { HelloOnlyHint = null }), "Uncertain policy");
        Check((info with { Account = (int)local.Kind }).Matches(owner, key, local), "Local account");
        foreach (int state in new[] { 0, 2, 3, 4 })
            Check(!(info with { State = state }).Matches(owner, key, msa), "Disabled, pending or failed");
        var settings = new DesktopSettings();
        var behavior = new DeviceOptions(0, true, UnlockMode.Active);
        settings.Remember(key, behavior);
        settings.SetResume(key);
        Check(!settings.MayResume(key, behavior, true), "No matching preference, cannot resume with ticket");
        settings.ApprovedTarget = DesktopSettings.Id(key);
        Check(settings.MayResume(key, behavior, true) && !settings.MayResume(key, behavior),
            "Configuration alone gives no login authority");
        var wake = behavior with { Mode = UnlockMode.OnWake };
        settings.Remember(key, wake);
        Check(settings.MayResume(key, wake, true) && !settings.MayResume(key + 1, wake, true),
            "Same device can switch return policy");
        var temp = System.IO.Directory.CreateTempSubdirectory("LockMe-Verify-");
        try
        {
            string path = System.IO.Path.Combine(temp.FullName, "settings.json");
            Check(settings.Save(path) && DesktopSettings.Load(path, out bool error).MayResume(key, wake, true)
                && !error, "Persistent preferences after restart");
            string json = System.IO.File.ReadAllText(path);
            Check(!json.Contains(owner) && !json.Contains("Ticket") && !json.Contains("Protected"), "No credentials in settings");
        }
        finally { temp.Delete(true); }

        settings.SetResume(null);
        for (ulong i = 1; i <= 256; ++i) settings.Remember(i, new());
        Check(settings.Devices.Count == 256 && settings.For(key) == wake, "Keep original approval at device limit");
        var delivery = new BootReport("Ready", DateTimeOffset.UtcNow, 123, 1, 3, 3, 2, true, -65, 100, "Consumed");
        Check(delivery.Summary.Contains("已接收") && !delivery.Summary.Contains("登录成功"), "Delivery is not sign-in");
        Check((delivery with { Delivery = "NoLoginUI" }).Summary.Contains("未等到登录组件"), "Boot timing hint");

        // Never open the user's real registration or write to the registry.
        var rules = Enrollment.Access(null);
        var acl = rules.GetAccessRules(true, true, typeof(SecurityIdentifier)).Cast<RegistryAccessRule>().ToList();
        Check(acl.Count == 2 && rules.AreAccessRulesProtected &&
            acl.All(r => r.IdentityReference.Value is "S-1-5-18" or "S-1-5-32-544"), "Protected private ACL");
        var who = new SecurityIdentifier(owner);
        var status = Enrollment.Access(who);
        Check(Enrollment.MatchesAccess(Enrollment.Access(null), rules) &&
            !Enrollment.MatchesAccess(rules, status) && !Enrollment.MatchesAccess(status, rules), "No overbroad access");
        var wrongOwner = Enrollment.Access(null);
        wrongOwner.SetOwner(who);
        Check(!Enrollment.MatchesAccess(rules, wrongOwner), "Deny writable owner");
        Check(status.GetAccessRules(true,true,typeof(SecurityIdentifier)).Cast<RegistryAccessRule>().Single(r =>
            r.IdentityReference.Equals(who)).RegistryRights == RegistryRights.ReadKey, "Owner may only read public status");
        byte[] id = RandomNumberGenerator.GetBytes(16);
        using var dummy = new SecureString();
        for (int i=0; i<80; i++) dummy.AppendChar((char)('A'+i%26));
        var encrypted = Enrollment.Protect(dummy, id);
        using var ticket = Enrollment.OpenTicket(encrypted.Ticket, id);
        Check(ticket.Length == 32 && ticket.IsReadOnly(), "Application receives a random ticket");
        byte[] inner = ProtectedData.Unprotect(encrypted.Protected,id,DataProtectionScope.LocalMachine);
        nint data = Marshal.SecureStringToGlobalAllocUnicode(ticket);
        try
        {
            Check(inner.Length == 194 && inner[^1] == 0 && inner[^2] == 0, "Limit and terminator");
            Check(Enumerable.Range(0,32).All(i => Marshal.ReadInt16(data,2*i) == 0x100 + inner[i]),
                "Separate ticket matches native contract");
            Check(Enumerable.Range(0,80).All(i => BitConverter.ToChar(inner,32+2*i) == 'A'+i%26),
                "Windows can consume the submitted test data");
        }
        finally { Marshal.ZeroFreeGlobalAllocUnicode(data); CryptographicOperations.ZeroMemory(inner); }
        id[3] ^= 0x80;
        try { using var wrong = Enrollment.OpenTicket(encrypted.Ticket,id); Check(false,"Wrong enrollment accepted"); }
        catch (CryptographicException) { checks++; }
        Console.WriteLine($"PASS  {checks} enrollment checks, synthetic data only");
    }
}
