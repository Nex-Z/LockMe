# LockMe · Rust 0.12.0 Beta 3 开发版

这个分支将 [v0.8.1](https://github.com/Nex-Z/LockMe/tree/v0.8.1) 的日常使用路径迁到 Rust。桌面程序、GPUI 界面、V2 登录组件和开机服务都可从 Rust 工作区构建。默认模拟，启用系统动作需要明确确认。保留旧版作为行为对照和恢复选项。

[下载已发布的 0.11.0 Beta 2 · Windows 11 x64](https://github.com/Nex-Z/LockMe/releases/tag/v0.11.0-beta.2) · [使用指南](GUIDE.md) · [验证范围和待测场景](VERIFICATION.md) · [风险与恢复](../SECURITY.md)

本页介绍当前源码。上方下载的 0.11.0 Beta 2 只支持单设备。要试用多设备功能，请按下方步骤构建。

在「设备与策略」里可打开 Windows 蓝牙配对设置、刷新列表，分别查看 Windows 连接状态和最近 8 秒的 BLE 信号。每台设备的「判定参数」提供可选的连接辅助锁屏，只在尚无广播时根据稳定连接后的持续断开辅助判断离开。连接本身不能授权解锁。详见[使用指南](GUIDE.md)。

「保护与登录」中可单独选择「仅自动解锁」的主动或亮屏模式。启用后 LockMe 不会发出锁屏请求。设备须先在已登录的本机桌面确认在场，收到 Windows 锁定通知并验证离开和返回后才可尝试登录。其余模式保留原有手动锁屏限制，开机登录独立配置。

![GPUI 面板，全部使用演示数据](panel-demo.png)

## 构建与使用

在 Windows x64 上使用 PowerShell 7、Rust stable 的 `x86_64-pc-windows-msvc` 工具链、MSVC 兼容链接器及 Windows 导入库。面板构建还需 MinGW 的 `windres.exe`，以及 Windows SDK 的 `fxc.exe`。没有后者时，脚本会借助 MinGW g++ 和 D3DCompiler 47 编译仓库里的小型 HLSL 工具。以下命令从仓库根目录运行。

```powershell
.\rust\Build.ps1
.\dist\rust\lockme-host.exe
```

首次构建需下载 Cargo.lock 指定的依赖。缓存齐全后可加 `-Offline`。脚本在 `dist\` 中生成解压目录和 Windows x64 ZIP，仅收录两个程序、[使用说明](GUIDE.md) 和[对照脚本](tools/Compare.ps1)。服务与 DLL 在构建时嵌入主程序，安装时校验版本和路径。直接用 Cargo 生成的无内嵌组件开发版不能安装。若 EXE 已运行且需更新，请先退出 Rust 托盘。GPUI 编译缓存位于 `%LOCALAPPDATA%\LockMe\BuildCache\gpui-target`。

ZIP 和对应的 `.zip.sha256` 使用工作区版本号命名。完整构建需要 `windres.exe` 为两个程序嵌入图标和版本。运行 `.\rust\tools\Test-Package.ps1 -IncludeProvider` 可检查摘要、桌面程序版本、四个文件和内嵌组件的字节，并在未注册状态下测试服务入口与 DLL。

| 入口 | 功能 |
| --- | --- |
| `lockme-host.exe` | 启动托盘并显示实时面板，重复启动会定位到已有面板 |
| `lockme-host.exe --background` | 只启动托盘和监听，不加载 GPUI |
| `lockme-host.exe --quit` | 请求当前会话的 Rust 程序保存并退出 |
| `lockme-panel.exe` | 双击时交给同目录下的后台程序启动或定位面板 |
| `lockme-panel.exe --demo` | 独立展示合成曲线和交互，不访问真实设备 |
| `lockme-panel.exe --demo protection` | 直接预览保护与登录页。也可换成 `devices`、`signal`、`learning`、`rules`、`history`、`settings` 或 `help` |

## 原生监听与界面

- [Windows 蓝牙适配](crates/lockme-host/src/radio.rs) 使用 WinRT 枚举已配对的经典蓝牙及 BLE 端点，按设备容器或相同地址合并，沿用原版设备键。名称仅供显示。最多 8 台设备共享一个被动 BLE 监听器，每台按广播源时间独立限流至每秒一条。不同设备可以同时上报，同一设备的多个地址共用限流计时。重叠地址、过期、乱序和无效读数均不会作为多台设备的证据。
- [设备组判定](crates/lockme-core/src/group.rs) 允许分别设置桌面锁屏与自动解锁。任一台在场即可时，全部离开才锁屏，任一返回即可解锁。需要全部在场时，任一离开就锁屏，全部在场才允许解锁。两项默认都只看主设备。只有本轮离开后返回的设备才能触发解锁，留在桌上的手机不能单独解除手表离开触发的锁屏。
- 在「设备与策略」页点「加入检测」，点选成员可查看各自的信号、阈值和学习记录。新成员默认不参与自动解锁。初始设备关联原授权，需在另一台设备旁点「仅检测此台」才能更换。更改主设备不会转移开机登录授权。重新授权后需要重新允许额外设备参与桌面解锁。详见[多设备设置](GUIDE.md#同时监测手机和手表)。
- [托盘](crates/lockme-host/src/tray.rs) 和 [监听线程](crates/lockme-host/src/worker.rs) 分离。暂停、睡眠、会话断开、无线电中断时清除判定依据，恢复后重新订阅屏幕状态并等待新信号。托盘支持刷新、标记、撤销和暂停 15 分钟。后台独立于登录前的服务。
- [实时面板](panel/src) 单独构建，按需启动。只通过父子进程标准管道交换状态和控制指令。队列有容量上限，界面暂时卡住不会阻塞采样。面板显示最近两分钟的原始值、平滑值、两个阈值、状态和事件。长间隔保留断点，关闭窗口后渲染进程退出。
- [纯 Rust 核心](crates/lockme-core/src/lib.rs) 无系统依赖。输入为时间、RSSI 和可选查询结果。即使没有新广播，调用者也要在截止时刻推进计时。`Snapshot::locked()` 只表示模拟状态。

## 自学习与回退

[学习模块](crates/lockme-core/src/learning.rs) 按设备分开保存桌前、显式回来、显式离开三类证据。它不使用自身判定或系统自动动作作为标签。桌前证据只取自活动本地控制台的默认输入桌面，要求最近 8 秒内有输入。它只能作为人在电脑旁的间接证据。程序不记录输入内容。

- 每类每小时最多保留 60 个读数，总计每类最多 720 个。有效期 14 天。稳定段至少持续 10 秒，相邻读数间隔不超过 5 秒，P90 与 P10 的差值不超过 12 dB。离开与返回参数支持独立开关。手动标记时序见[使用说明](GUIDE.md)。
- 每分钟在稳定在场时评估。根据桌前信号偏弱一端、离开信号偏强一端估算区间，至少保持 5 dB 的阈值间隔。样本不足或两组过于接近时保留参数。调整返回阈值还需要独立的回来标记。
- 没有足够离开标记时，只有三个不同小时的新桌前记录都能回放出可修正的误离开，才会略微下调离开阈值。此路径最多比读取的桌面版基线低 4 dB。离开和返回各自计时，每次自动调整不超过 2 dB，修改过的阈值等待至少 24 小时。清空样本保留现有阈值和冷却时间。
- 候选参数要通过已标注片段回放。发现新增误判时拒绝应用。后续证据揭示退化时，恢复上一组并暂停学习。用户也可以手动改值或撤销。静默和信号强弱无法独立证明用户身份。
- [本机存储](crates/lockme-host/src/store.rs) 读取桌面版的设备选择、有效参数、学习开关及日志保留天数。预览配置与证据单独保存至 `%LOCALAPPDATA%\LockMe\RustPreview`。日志按 UTC 日期和进程启动轮换，旧版保留天数为 0 时停写 CSV。学习证据单独管理。请勿将个人日志、设备配置或真实截图提交到仓库。

## 并行测量

在两版都开启日志、监听同一台设备、采用相同被动参数时执行。调整学习参数后，状态不再保证相同。请先等两边取得至少三个读数，避免刚启动的平滑窗口缺少旧样本。

```powershell
# 两个窗口都打开，比较 WPF 与 Rust 两个进程之和
.\rust\tools\Compare.ps1 -Seconds 120 -IncludePanel

# 关闭 Rust 窗口并最小化 WPF 后，比较常驻开销
.\rust\tools\Compare.ps1 -Seconds 120

# 只回看已有记录，起止参数为 Unix 毫秒
$end = [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds()
.\rust\tools\Compare.ps1 -SinceMs ($end - 600000) -UntilMs $end
```

脚本只返回汇总。按记录时间就近匹配，允许相差 500 毫秒，样本不复用，每段首尾各剔除 500 毫秒。匹配率的分母取两边样本数较大值。离开和返回分开对齐，每个事件最多匹配一次，容许 10 秒偏差，单独统计未匹配次数、时间差中位数和最大绝对偏差。正值表示 Rust 较晚。时间差反映记录环节，不能代表 Windows 解锁耗时。没有人工标记时无法判断哪次是真实离开。

CPU 为逻辑处理器归一化后的整机占比，工作集含共享驻留页，合计可能重复计入共享页。私有提交量不等同于物理内存。脚本不测显存和电池功耗，也不统计旧版可能另行运行的系统服务。

## 验证

以下命令从仓库根目录运行。仅原版对照测试需要 .NET 10 SDK。

```powershell
Set-Location rust
cargo fmt --all --check
cargo fmt --manifest-path panel/Cargo.toml --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --release --workspace --locked
cargo run --locked -p lockme-core --example walk
cargo test --release --locked -p lockme-core --test parity -- --ignored --nocapture
```

[参考程序](tools/oracle/Program.cs) 直接编译原版的 [Presence.cs](../src/Presence.cs)。[逐步对照](crates/lockme-core/tests/parity.rs) 在 22 组合成轨迹共 6,232 步上比较每步的 14 个字段，包括阶段、滤波、证据计数、确认窗口、截止时间和可否调参。测试包含重复、乱序、强度短暂回落、刚过期与同时到达的事件。

如需追加历史回放，在当前 PowerShell 会话中指定桌面版导出的完整 CSV 或 Rust 手动导出的检测 CSV。后者使用相对毫秒，省略真实本地时间。两种格式都使用默认被动参数和每一轮的相对时间，只将原始 RSSI 当作输入。其他事件推进时钟。测试清理临时对照文件。

```powershell
$env:LOCKME_REPLAY = (Resolve-Path '.\local-recording.csv').Path
try {
    cargo test --release --locked -p lockme-core --test parity -- --ignored --nocapture
} finally {
    Remove-Item Env:LOCKME_REPLAY
}
```

## 迁移进度

| 范围 | 状态 |
| --- | --- |
| 核心判定与回放 | 被动、混合和初始离开状态均有 C# 对照 |
| Windows 后台与托盘 | 多设备共享 BLE 监听，支持经典蓝牙混合查询，检测与界面独立，使用与原版相同的保护互斥量 |
| GPUI 与学习 | 设备选择、实时曲线、保护、校准、历史、导出、参数、学习、回退和帮助 |
| [锁屏策略](crates/lockme-core/src/protection.rs) | 本机空闲、WTS 确认、手动锁屏保护、主动及手动亮屏返回 |
| [授权与清理](crates/lockme-host/src/setup.rs) | 支持已绑定的长期授权，安装、启用开机服务、撤销均独立确认。旧版临时密码模式未迁入 |
| [登录组件](crates/lockme-provider) 和 [平台层](crates/lockme-platform) | x64 COM DLL 及与原版长期授权协议兼容的桌面端。原版安装由原版管理 |
| [开机服务](crates/lockme-boot) | 仅自动启动阶段的 60 秒检测，绑定会话和设备的短时结果。服务不处理密码 |
| 待验收 | 尚未完成多台真实硬件的联合验证。不同品牌和旧设备的广播稳定性、真实安装与回滚、微软及本地账户登录、睡眠和断线恢复、长时间漂移仍待验证。详见[检查表](VERIFICATION.md) |
