using System.Diagnostics;

namespace LockMe;

internal enum UnlockMode { Manual, Active, OnWake }

internal interface IWindowsSession
{
    bool Available { get; }
    bool Local { get; }
    bool Locked { get; }
    double? IdleSeconds { get; }
    bool RequestLock();
    bool RequestDisplay();
    bool? DisplayOn { get; }
    bool RequestUnlock();
}

// Only a fresh near reading can arm a departure. Cancellation consumes
// that departure, even if the detector keeps reporting away for hours.
internal sealed class LockCoordinator(IWindowsSession windows, Action<string, string> report)
{
    internal const int RequiredIdleSeconds = 15;
    private const int ConfirmationSeconds = 5;
    private enum State { Off, Waiting, Armed, WaitingForIdle, Requested, WakeOnReturn, Locked }
    private State _state;
    private UnlockMode _mode;
    // Only the lock confirmation can establish an uninterrupted lit screen.
    // A later notification, an automatic wake or an unknown state cannot.
    private enum Screen { Unknown, LitSinceLock, Off, AwaitManualWake }
    private Screen _screen;
    private bool _reportedWait;
    private DateTimeOffset? _manualWake;
    private DateTimeOffset? _lastWakeSignal;
    internal DateTimeOffset? WakeTime => _manualWake;
    private DateTimeOffset _since;
    private long _requestTimestamp;

    public string Status { get; private set; } = "未启用自动锁屏";
    internal bool Protecting => _state == State.Armed;
    internal bool LockPending => _state == State.Requested;
    internal bool Enabled => _state != State.Off;

    public void Start(bool real, UnlockMode mode)
    {
        Stop();
        if (!real) return;
        if (!windows.Available || !windows.Local || windows.Locked || !ValidIdle(windows.IdleSeconds))
        {
            Change(State.Off, "无法启动", "请在已解锁的本机桌面重新开始");
            return;
        }
        _mode = mode;
        Change(State.Waiting, "自动锁屏", "等待设备在附近发出强信号");
    }

    public void Stop()
    {
        _state = State.Off;
        _mode = UnlockMode.Manual;
        _manualWake = null;
        _screen = Screen.Unknown;
        _reportedWait = false;
        Status = "未启用自动锁屏";
    }

    public void ReconfirmPresence()
    {
        if (_state == State.Armed)
            Change(State.Waiting, "重新确认", "阈值已调整，等待再次确认设备在附近");
    }

    private bool Active()
    {
        if (_state == State.Off) return false;
        if (windows.Available && windows.Local) return true;
        Change(State.Off, "自动锁屏", "本机会话中断，请重新开始");
        return false;
    }

    public void Tick(DateTimeOffset now, bool away, bool freshNear, bool radioHealthy, bool newStrong = false)
    {
        if (!Active()) return;
        if (!radioHealthy)
        {
            if (_state != State.Waiting)
                Change(State.Waiting, "蓝牙中断", "等待重新确认设备在附近");
            return;
        }

        if (_state == State.Requested)
        {
            // A successful API return is not a lock confirmation. Even if
            // polling sees a lock first, wait for the matching WTS event.
            if ((now - _since).TotalSeconds is < 0 or >= ConfirmationSeconds || RequestExpired)
                Change(State.Waiting, "确认超时", "未收到锁屏确认，本次不再重试");
            else if (!away || freshNear)
                Change(State.Waiting, "设备返回", "锁屏请求已发出，本次不再尝试解锁");
            return;
        }

        if (windows.Locked)
        {
            if (_state == State.WakeOnReturn) CheckReturn(now, away, freshNear, newStrong);
            else if (_state != State.Locked) ExternalLock();
            return;
        }

        if (_state is State.Locked or State.WakeOnReturn)
        {
            // A missed unlock must also invalidate the display permission.
            OnSessionChange(false);
            return;
        }
        if (!away)
        {
            if (_state == State.WaitingForIdle)
                Change(State.Waiting, "取消锁屏", "离开条件不再满足");
            if (freshNear && _state == State.Waiting)
                Change(State.Armed, "确认在场", "保护中 · 离开且空闲 15 秒后锁屏");
            return;
        }
        if (_state is State.Armed or State.WaitingForIdle)
        {
            if (freshNear) Change(State.Waiting, "跳过锁屏", "设备状态不确定");
            else CheckDeparture(now);
        }
    }

    private static bool ValidIdle(double? idle) =>
        idle is double seconds && double.IsFinite(seconds) && seconds >= 0;

    public void OnDisplayChange(DateTimeOffset now, bool on)
    {
        if (_mode != UnlockMode.OnWake || _state != State.WakeOnReturn || !Active() || !windows.Locked) return;
        if (!on)
        {
            ResetScreen(Screen.Off);
            return;
        }
        if (_screen != Screen.Off) return;
        _screen = Screen.AwaitManualWake;
        _reportedWait = false;
        _manualWake = null;
        if (windows.DisplayOn != true || windows.IdleSeconds is not (>= 0 and <= 2))
        {
            Change(State.WakeOnReturn, "忽略亮屏", "没有检测到近期本机操作，等待下次手动亮屏");
            return;
        }
        _manualWake = now;
        _lastWakeSignal = null;
        Change(State.WakeOnReturn, "手动亮屏", "等待亮屏后的新信号，最多 8 秒");
    }

    private void ResetScreen(Screen screen)
    {
        if (_screen == screen) return;
        _manualWake = null;
        _screen = screen;
        _reportedWait = false;
        Change(State.WakeOnReturn, "屏幕状态", screen == Screen.Off
            ? "屏幕已熄灭，等待手动亮屏" : "屏幕状态未知，暂停自动解锁");
    }

    private void CheckReturn(DateTimeOffset now, bool away, bool freshNear, bool newStrong)
    {
        bool near = !away && freshNear;
        if (_mode == UnlockMode.OnWake)
        {
            bool? on = windows.DisplayOn;
            if (on != true) ResetScreen(on == false ? Screen.Off : Screen.Unknown);
            if (_screen != Screen.LitSinceLock && _manualWake == null)
            {
                if (near && !_reportedWait)
                {
                    _reportedWait = true;
                    Change(State.WakeOnReturn, "等待亮屏", _screen == Screen.Unknown
                        ? "已确认返回，无法确认屏幕状态，请手动登录"
                        : "已确认返回，等待熄屏后由你手动亮屏");
                }
                return;
            }
            if (_manualWake is { } wake)
            {
                if ((now - wake).TotalSeconds is < 0 or > 8)
                {
                    _manualWake = null;
                    _reportedWait = true;
                    Change(State.WakeOnReturn, "亮屏超时", "未确认设备在场，等待下一次手动亮屏");
                    return;
                }
                // A real sample can precede the timer that confirms presence.
                // Never carry post-wake evidence into a subsequent departure.
                if (away) _lastWakeSignal = null;
                else if (newStrong) _lastWakeSignal = now;
                if (!Session.Recent(now, _lastWakeSignal, 6)) return;
            }
        }
        if (!near || _mode == UnlockMode.Manual) return;
        _state = State.Locked;
        if (_mode == UnlockMode.Active) windows.RequestDisplay();
        if (_state != State.Locked || !windows.Local || !windows.Locked) return;
        bool sent = windows.RequestUnlock();
        if (_state == State.Locked)
            Change(State.Locked, sent ? "解锁触发" : "未能请求解锁",
                sent ? (_mode == UnlockMode.Active ? "主动解锁" : _screen == Screen.LitSinceLock
                    ? "屏幕持续亮起，设备已返回" : "手动亮屏后已复核信号") + "，等待 Windows 登录组件"
                    : "未获得本次授权，请手动登录");
    }

    private void CheckDeparture(DateTimeOffset now)
    {
        var idle = windows.IdleSeconds;
        if (!ValidIdle(idle))
        {
            Change(State.Waiting, "跳过锁屏", "无法确认电脑空闲时间");
            return;
        }
        // At least three seconds of idle preceded the wait. Require one
        // second of overlap even with delayed or slightly skewed ticks.
        double elapsed = (now - _since).TotalSeconds;
        if (idle < 3 || (_state == State.WaitingForIdle
            && (elapsed is < 0 or > RequiredIdleSeconds || idle <= elapsed + 1)))
        {
            Change(State.Waiting, "跳过锁屏", "检测到操作或等待超时，本次不锁屏");
            return;
        }
        if (idle < RequiredIdleSeconds)
        {
            if (_state != State.WaitingForIdle)
            {
                _since = now;
                Change(State.WaitingForIdle, "等待空闲", "等待空闲满 15 秒，操作电脑将取消");
            }
            return;
        }

        _since = now;
        _requestTimestamp = Stopwatch.GetTimestamp();
        bool accepted = windows.RequestLock();
        // A nested session change or interruption takes precedence.
        if (_state is not (State.Armed or State.WaitingForIdle)) return;
        if (accepted)
            Change(State.Requested, "请求锁屏", "已请求锁屏，等待 Windows 确认");
        else
            Change(State.Waiting, "锁屏失败", "锁屏请求失败，本次不再重试");
    }

    // WTS identifies the session, not the caller. Bound the correlation
    // even when the dispatcher has not run a timer tick in the meantime.
    private bool RequestExpired => Stopwatch.GetElapsedTime(_requestTimestamp).TotalSeconds >= ConfirmationSeconds;

    public void OnSessionChange(bool locked)
    {
        if (!Active()) return;
        _manualWake = null;
        _screen = Screen.Unknown;
        _reportedWait = false;
        if (!locked)
        {
            Change(State.Waiting, "等待在场", "Windows 已解锁，等待设备在附近");
            return;
        }
        if (_state == State.Locked) return;
        if (_state != State.Requested || RequestExpired || !windows.Locked)
        {
            ExternalLock();
            return;
        }
        // A new key press (including Win+L) makes attribution uncertain.
        var idle = windows.IdleSeconds;
        bool allow = _mode != UnlockMode.Manual && ValidIdle(idle) && idle >= RequiredIdleSeconds;
        if (allow && _mode == UnlockMode.OnWake)
            _screen = windows.DisplayOn switch { true => Screen.LitSinceLock, false => Screen.Off, _ => Screen.Unknown };
        Change(allow ? State.WakeOnReturn : State.Locked, "解锁策略", !allow ? "Windows 已锁定，请手动登录"
            : _mode == UnlockMode.Active ? "Windows 已锁定，设备返回后尝试解锁"
            : _screen == Screen.LitSinceLock ? "锁屏时屏幕亮着，保持亮屏则返回后直接尝试解锁"
            : _screen == Screen.Off ? "锁屏时屏幕已熄灭，等待手动亮屏"
            : "锁屏时屏幕状态未知，等待熄屏后手动亮屏");
    }

    private void ExternalLock() => Change(State.Locked, "解锁策略", "外部锁定，本次不自动解锁");

    private void Change(State state, string label, string status)
    {
        _state = state;
        Status = status;
        report(label, status);
    }
}
