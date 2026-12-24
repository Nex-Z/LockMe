using System.Buffers.Binary;
using System.ComponentModel;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Security;
using System.Security.Cryptography;
using System.Security.Principal;

namespace LockMe;

// The session holds either a temporary password or a scoped random ticket.
// An enrolled ticket is sent only to the separate enrolled provider.
// A short-lived offer must exist in the current locked console session.
internal sealed class UnlockSession : IDisposable
{
    [DllImport("kernel32.dll")] private static extern long GetTickCount64();
    private const int Ready = 1, Received = 2, Submitted = 3, Accepted = 4, Rejected = 5, Expired = 6;
    private readonly SecureString _authorization;
    private readonly string _sid, _base;
    private readonly int _session;
    private readonly Action<string,string> _report;
    private LocalSection? _intent, _offer, _request;
    private long? _started;
    private int _progress;
    private bool _closed;
    private readonly bool _enrolled;
    internal bool Pending => _started.HasValue;

    public UnlockSession(SecureString input, Action<string,string> report, bool enrolled = false)
    {
        if (input.Length is < 1 or > 80) throw new ArgumentOutOfRangeException(nameof(input));
        using var self = WindowsIdentity.GetCurrent();
        using var process = Process.GetCurrentProcess();
        _sid = self.User?.Value ?? throw new UnauthorizedAccessException();
        _session = process.SessionId;
        if (self.IsSystem || _session <= 0) throw new UnauthorizedAccessException();
        _enrolled = enrolled;
        _base = (enrolled ? @"Local\LockMe.V08." : @"Local\LockMe.V06.") + _sid + ".";
        _report = report;
        _authorization = input.Copy();
        _authorization.MakeReadOnly();
        try
        {
            _intent = LocalSection.Create(_base + "Armed", _sid, sizeof(int));
            Marshal.WriteInt32(_intent.Address, _session);
        }
        catch { Dispose(); throw; }
    }

    internal bool Begin()
    {
        if (_closed || Pending) return false;
        _started = GetTickCount64();
        return true;
    }

    internal void Advance(bool safe)
    {
        if (_started is not long start || _closed) return;
        try
        {
            if (!safe && _progress < Submitted) { Fail("信号或会话发生变化，已取消"); return; }
            long elapsed = GetTickCount64() - start;
            _offer ??= LocalSection.OpenSystem(_base + "Offer", 328);
            int status = _offer == null ? 0 : Marshal.ReadInt32(_offer.Address);
            if (_request == null)
            {
                if (elapsed > 5000) { Fail("登录界面未就绪，可能需要先打开 Windows 登录界面"); return; }
                if (_offer == null || status == 0) return;
                if (status != Ready) { Fail("组件未提供新的授权通道"); return; }
                if (!AccountCompatibility.Read().CanTryPassword ||
                    !(_enrolled ? SignInComponent.Persistent.Installed : SignInComponent.Installed))
                { Fail("账户或登录组件状态已改变"); return; }
                Thread.MemoryBarrier();
                int count = Marshal.ReadInt32(_offer.Address, 4);
                if (count is < 280 or > 320) { Fail("登录组件版本不匹配"); return; }
                byte[] publicPart = new byte[count];
                Marshal.Copy(_offer.Address + 8, publicPart, 0, count);
                long tick = GetTickCount64();
                var sealedData = Seal(publicPart, _authorization, _session, tick);
                _request = LocalSection.Create(_base + "Request", _sid, 272);
                Marshal.WriteInt32(_request.Address, 4, _session);
                Marshal.WriteInt64(_request.Address, 8, tick);
                Marshal.Copy(sealedData, 0, _request.Address + 16, sealedData.Length);
                Thread.MemoryBarrier();
                Marshal.WriteInt32(_request.Address, 1);
                _progress = Ready;
                _report("解锁请求", "已发送本次授权，等待登录组件");
                return;
            }
            if (status is Rejected or Expired)
            {
                Fail(status == Rejected ? "Windows 或登录组件拒绝了请求" : "授权已过期");
                return;
            }
            if (status > _progress && status is >= Received and <= Accepted)
            {
                _progress = status;
                _report("登录进度", status switch
                {
                    Received => "登录组件已收到请求",
                    Submitted => "已向 Windows 提交验证",
                    _ => "系统返回认证成功，等待会话解锁确认"
                });
            }
            if (elapsed > 12000) Fail("未收到系统解锁确认");
        }
        catch (Exception error) when (error is Win32Exception or UnauthorizedAccessException or
            CryptographicException or InvalidOperationException or ArgumentException or SecurityException)
        {
            Fail("本机授权通道不可用");
        }
    }

    // No managed plaintext string or plaintext shared mapping. Encrypt only
    // with a newly issued Windows CNG public key from the SYSTEM-owned view.
    internal static byte[] Seal(byte[] blob, SecureString secret, int session, long tick)
    {
        if (secret.Length is < 1 or > 80) throw new ArgumentOutOfRangeException(nameof(secret));
        using var key = CngKey.Import(blob, CngKeyBlobFormat.GenericPublicBlob);
        using var rsa = new RSACng(key);
        if (rsa.KeySize != 2048) throw new CryptographicException();
        Span<byte> content = stackalloc byte[16 + secret.Length * 2];
        BinaryPrimitives.WriteInt64LittleEndian(content, tick);
        BinaryPrimitives.WriteInt32LittleEndian(content[8..], session);
        BinaryPrimitives.WriteInt32LittleEndian(content[12..], secret.Length);
        var clear = Marshal.SecureStringToGlobalAllocUnicode(secret);
        try
        {
            for (int i = 0; i < secret.Length; i++)
                BinaryPrimitives.WriteInt16LittleEndian(content[(16 + i * 2)..], Marshal.ReadInt16(clear, i * 2));
            return rsa.Encrypt(content, RSAEncryptionPadding.OaepSHA256);
        }
        finally
        {
            CryptographicOperations.ZeroMemory(content);
            Marshal.ZeroFreeGlobalAllocUnicode(clear);
        }
    }

    internal void EndLock()
    {
        if (_request != null) Marshal.WriteInt32(_request.Address, 0);
        _request?.Dispose();
        _offer?.Dispose();
        _request = _offer = null;
        _started = null;
        _progress = 0;
    }

    // WTS can arrive between two UI ticks. Keep a manual sign-in separate
    // from an explicit positive result for this particular request.
    internal void OnUnlocked()
    {
        if (!Pending) return;
        int status = _offer == null ? 0 : Marshal.ReadInt32(_offer.Address);
        if (status is Rejected or Expired)
        {
            Fail("本次自动验证未通过，Windows 已通过其他方式解锁");
            return;
        }
        _report("解锁核对", _request != null && status == Accepted
            ? "登录组件返回成功，同一会话已解锁"
            : "会话已解锁，未取得本次自动验证的成功回执，无法确定解锁方式");
        EndLock();
    }

    private void Fail(string reason)
    {
        Dispose();
        _report("自动解锁暂停", reason + "。请手动登录，停止检测后重新授权");
    }

    public void Dispose()
    {
        if (_closed) return;
        _closed = true;
        EndLock();
        if (_intent != null) Marshal.WriteInt32(_intent.Address, 0);
        _intent?.Dispose();
        _intent = null;
        _authorization.Dispose();
    }
}
