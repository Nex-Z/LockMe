//! Separate, visible and explicitly elevated per-operation setup. An invocation,
//! including one from a command line, is a request only. The elevated process
//! rechecks the local user and pairing, and asks again before any changes.
mod approval;
mod native;
mod request;
#[cfg(test)]
mod tests;

use crate::radio::{self, Device};
use lockme_core::Policy;
use lockme_platform::{
    administrator,
    session::{self, Account},
    token_sid, vault,
};
use request::{Command, Request};
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize};

type Result<T> = std::result::Result<T, Failure>;
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
#[repr(i32)]
enum Failure {
    Cancel = 1223,
    Session = 10,
    Request,
    Device,
    Package,
    Conflict,
    Consent,
    Registration,
    Recovery,
    Service,
    Enrollment,
    Version,
}
use Failure::*;

fn explain(code: i32) -> String {
    match code {
        1223 => "已取消更改",
        10 => "请使用同一账户在已解锁的本机桌面确认管理员权限",
        11 => "设置请求无效，请重新选择操作",
        12 => "已配对设备发生变化，请刷新设备列表",
        13 => "缺少配套组件或本机安装路径未通过检查，请使用完整发行包",
        14 => "已有授权、组件或其他安装任务，未覆盖现有配置",
        15 => "无法完成 Windows 凭据确认，请检查密码登录选项",
        16 => "无法完成登录组件注册，已取消本次授权",
        17 => "清理未完成，请关闭正在使用组件的程序后用原发行包重试撤销",
        18 => "开机服务变更未完成，请检查现有服务并使用原发行包管理",
        19 => "请先确认当前账户和设备已在此版本完成授权",
        20 => "组件与当前发行包版本不一致，请使用安装时的原发行包撤销后再升级",
        _ => "设置未完成，请检查管理员权限、登录组件和服务状态",
    }
    .into()
}

pub fn launch(cmd: &str, device: &Device, rules: Policy) -> std::result::Result<(), String> {
    let result = (|| {
        let cmd = Command::parse(cmd)?;
        let account = identity(cmd)?;
        let request = Request::new(cmd, &account, device, rules)?;
        native::confirm(&request, device)?;
        if identity(cmd)? != account {
            return Err(Session);
        }
        native::launch(&request.arguments())
    })();
    match result {
        Ok(0) => Ok(()),
        Ok(status) => Err(explain(status)),
        Err(failure) => Err(explain(failure as i32)),
    }
}

pub fn run(args: &[String]) -> i32 {
    match execute(args) {
        Ok(()) => 0,
        Err(e) => e as i32,
    }
}

#[derive(PartialEq, Eq)]
struct Identity {
    account: Account,
    session: u32,
}

fn identity(cmd: Command) -> Result<Identity> {
    let session = session::console().ok_or(Session)?;
    let account = if cmd.removes() {
        Account::interactive_for_cleanup()
    } else {
        Account::interactive()
    }
    .ok_or(Session)?;
    if token_sid().as_ref() != Some(&account.sid) || session::locked() != Some(false) {
        return Err(Session);
    }
    Ok(Identity { account, session })
}

fn execute(args: &[String]) -> Result<()> {
    let request = Request::parse(args)?;
    if !cfg!(target_arch = "x86_64") || !administrator() {
        return Err(Session);
    }
    let _exclusive = native::exclusive()?;
    let user = identity(request.cmd)?;
    let selected = resolve(&request, &user)?;
    let approval = approval::Plan::check(request.cmd, &user.account, selected.as_ref())?;
    native::confirm_elevated(&request, selected.as_ref())?;
    let sealed = if request.cmd == Command::Enroll {
        let id = vault::random().filter(|id| *id != [0; 16]).ok_or(Consent)?;
        if identity(request.cmd)? != user {
            return Err(Session);
        }
        Some((id, native::consent(&id)?))
    } else {
        None
    };
    let selected = resolve(&request, &user)?;
    if identity(request.cmd)? != user || !administrator() {
        return Err(Session);
    }
    if approval != approval::Plan::check(request.cmd, &user.account, selected.as_ref())? {
        return Err(Conflict);
    }
    approval.apply(&user.account, selected.as_ref(), request.rules, sealed)
}

fn resolve(request: &Request, user: &Identity) -> Result<Option<Device>> {
    if request.cmd.removes() {
        request.matches(user, None).then_some(None).ok_or(Session)
    } else {
        // SAFETY: this isolated setup thread owns this WinRT initialization.
        unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.map_err(|_| Failure::Device)?;
        let devices = radio::devices();
        unsafe { RoUninitialize() };
        request
            .select(user, devices.map_err(|_| Failure::Device)?)
            .map(Some)
    }
}
