**Windows 11 x64 · Rust + GPUI · 公开测试版**

下载 [LockMe-Rust-v0.11.0-beta.2-win-x64.zip](https://github.com/Nex-Z/LockMe/releases/download/v0.11.0-beta.2/LockMe-Rust-v0.11.0-beta.2-win-x64.zip)，完整解压后双击 `lockme-host.exe`。打开左上角的「设备」，选择已在 Windows 配对的手机或手表。无需手机 App。一次检测一台设备，新设备默认仅模拟。

![LockMe 设备概览，使用演示数据](https://raw.githubusercontent.com/Nex-Z/LockMe/v0.11.0-beta.2/rust/panel-demo.png)

### Beta 2 的变化

- **设备概览**集中显示在场状态、实际保护模式、蓝牙信号和学习进度。点对应行查看详情。暂停检测后，设备图变灰并隐藏旧读数。
- **导航**改为左上角返回和快捷切换。按 Ctrl + 1 至 5 切换主要页面，Ctrl + D 选择设备，Ctrl + 逗号打开设置。保护模式需要确认，按 Esc 可取消。
- **信号曲线**显示最近两分钟的变化。点开「蓝牙信号」可对照原始值、平滑值、判定阈值和最近事件。长时间没有广播会在图中留空。
- **保护诊断**区分保护就绪、锁屏和解锁事件。可选的一次性开机核验会在重启后核对本轮服务状态和登录回执。默认不启用，详见[核验说明](https://github.com/Nex-Z/LockMe/blob/v0.11.0-beta.2/rust/VERIFICATION.md#桌面接管与下一次重启核验)。

### 升级前请看

仅使用桌面功能时，先备份设置，从托盘退出旧版，再将 ZIP 中的四个文件一起解压到原目录。只保留一个桌面版本自动启动。

如果已用旧 Rust 版安装登录组件，请保留原发行包，先用原版切回模拟、关闭开机登录并撤销授权。旧 WPF 组件仍由原工具管理。退出托盘不会停用独立的开机服务。详见[升级和恢复](https://github.com/Nex-Z/LockMe/blob/v0.11.0-beta.2/rust/GUIDE.md#升级和恢复)。

**主动解锁、亮屏解锁和开机登录仍属实验功能。** 组件未签名，真实账户登录、冷启动和恢复尚未完成端到端验收。蓝牙信号无法确认本人身份。建议先试「仅模拟」或「离开锁屏 · 手动登录」，保留独立的 Windows 登录方式。

### 构建与校验

本次通过 165 项默认测试，并完成 C# 对照回放和发行包检查。在下载目录运行以下命令，将输出与 [SHA-256 文件](https://github.com/Nex-Z/LockMe/releases/download/v0.11.0-beta.2/LockMe-Rust-v0.11.0-beta.2-win-x64.zip.sha256)中的摘要对照。

```powershell
Get-FileHash .\LockMe-Rust-v0.11.0-beta.2-win-x64.zip -Algorithm SHA256
```

[使用指南](https://github.com/Nex-Z/LockMe/blob/v0.11.0-beta.2/rust/GUIDE.md) · [验证记录](https://github.com/Nex-Z/LockMe/blob/v0.11.0-beta.2/rust/VERIFICATION.md) · [安全与恢复](https://github.com/Nex-Z/LockMe/blob/v0.11.0-beta.2/SECURITY.md) · [完整变更](https://github.com/Nex-Z/LockMe/compare/v0.11.0-beta.1...v0.11.0-beta.2)
