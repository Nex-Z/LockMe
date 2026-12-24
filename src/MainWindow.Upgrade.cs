using System.Windows.Interop;

namespace LockMe;

public partial class MainWindow
{
    internal bool PrepareUpgrade()
    {
        if (_closed || _exiting || _loading || _managingApproval || !IsEnabled || ComponentDispatcher.IsThreadModal ||
            OwnedWindows.Count != 0 || _settingsFailed || _journal.Failed) return false;

        if (_session.Running)
        {
            RememberDevice();
            SaveLearning();
        }
        _journal.Flush();
        if (_settingsFailed || _learningSaveFailed || _journal.Failed) return false;

        // Never interrupt an in-flight lock / unlock, including the narrow
        // interval between requesting a lock and receiving its WTS event.
        return _windows is { Local: true, Locked: false } && (!_session.Running || !_osLocked) &&
            _actions?.LockPending != true && _authorization?.Pending != true;
    }

    internal void ExitForUpgrade()
    {
        // The normal close path releases Windows resources, checkpoints
        // learning and drains the journal before App releases its lease.
        AllowExit();
        Close();
    }
}
