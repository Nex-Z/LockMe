//! Management API for the elevated installer. No registration on startup.
//! The caller embeds its matching boot binary and verifies explicit approval
//! (including same-user elevation for a selected device) before invoking it.

mod binding;
mod os;
mod setup;

/// True if the fixed service name is present, including a legacy installation.
/// This does not imply that the installed binary belongs to this build.
pub fn installed() -> bool {
    setup::installed()
}

/// Install a new disabled service, restrict it, and enable it for next boot.
/// No existing service or directory is adopted or overwritten.
pub fn install(binary: &[u8], binding: Option<&[u8]>) -> Result<(), String> {
    setup::install(binary, binding).map_err(|code| match code {
        183 | 1073 => "已有同名服务或安装目录，请先使用原版本卸载。".into(),
        5 => "安装需要管理员确认及对应的访问权限。".into(),
        _ => format!("无法完成开机检测服务安装，请检查服务状态（错误 {code}）。"),
    })
}

/// Remove only this build's exact service and executable. Preserve other files.
pub fn uninstall(binary: &[u8]) -> Result<(), String> {
    setup::uninstall(binary).map_err(|code| match code {
        183 => "服务或程序与本版本不匹配，请使用原版本卸载。".into(),
        5 => "卸载需要管理员确认及对应的访问权限。".into(),
        _ => format!("无法完成开机检测服务卸载，请检查服务状态（错误 {code}）。"),
    })
}
