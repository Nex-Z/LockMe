# LockMe · Rust 0.9 对照版

这个分支用于在同一台 Windows 电脑上对比 [v0.8.1](https://github.com/Nex-Z/LockMe/tree/v0.8.1) 和 Rust。对照版能独立读取配对设备的蓝牙广播、判断离开和返回、学习阈值，**仅模拟判定**。它不会接管密码、系统登录、真实锁屏或开机服务。

![GPUI 面板，全部使用演示数据](panel-demo.png)

## 构建与使用

在 Windows x64 上使用 PowerShell 7、Rust stable 的 `x86_64-pc-windows-msvc` 工具链、MSVC 兼容链接器及 Windows 导入库。面板构建还需 MinGW 的 `windres.exe`，以及 Windows SDK 的 `fxc.exe`。没有后者时，脚本会借助 MinGW g++ 和 D3DCompiler 47 编译仓库里的小型 HLSL 工具。以下命令从仓库根目录运行。

```powershell
.\rust\Build-Preview.ps1
.\dist\rust-preview\lockme-host.exe
```

首次构建需下载 Cargo.lock 指定的依赖。缓存齐全后可加 `-Offline`。脚本在 `dist\` 中生成解压目录和 Windows x64 ZIP，仅收录两个程序、[使用说明](PREVIEW.md) 和[对照脚本](tools/Compare.ps1)。若 EXE 已运行且需更新，请先退出 Rust 托盘。构建不修改桌面版。GPUI 的编译缓存位于 `%LOCALAPPDATA%\LockMe\BuildCache\gpui-target`。

| 入口 | 功能 |
| --- | --- |
| `lockme-host.exe` | 启动托盘并显示实时面板，重复启动会定位到已有面板 |
| `lockme-host.exe --background` | 只启动托盘和监听，不加载 GPUI |
| `lockme-host.exe --quit` | 请求当前会话的对照版保存并退出 |
| `lockme-panel.exe --demo` | 独立展示合成曲线和交互，不访问真实设备 |

## 原生监听与界面

- [Windows 蓝牙适配](crates/lockme-host/src/radio.rs) 使用 WinRT 枚举已配对的经典蓝牙及 BLE 端点，按设备容器或相同地址合并，沿用原版设备键。名称仅供显示。被动监听接收当前设备的广播，按源时间每秒最多接收一条，丢弃过期、乱序和无效读数。当前实测范围是单设备被动模式。
- [托盘](crates/lockme-host/src/tray.rs) 和 [监听线程](crates/lockme-host/src/worker.rs) 分离。暂停、睡眠、会话断开、无线电中断时清除判定依据，重连后等待新信号。托盘支持刷新、标记和撤销。未注册为系统服务。
- [实时面板](panel/src) 单独构建，按需启动。只通过父子进程标准管道交换状态和控制指令。队列有容量上限，界面暂时卡住不会阻塞采样。面板显示最近两分钟的原始值、平滑值、两个阈值、状态和事件。长间隔保留断点，关闭窗口后渲染进程退出。
- [纯 Rust 核心](crates/lockme-core/src/lib.rs) 无系统依赖。输入为时间、RSSI 和可选查询结果。即使没有新广播，调用者也要在截止时刻推进计时。`Snapshot::locked()` 只表示模拟状态。

## 自学习与回退

[学习模块](crates/lockme-core/src/learning.rs) 按设备分开保存桌前、显式回来、显式离开三类证据。它不使用自身判定或系统自动动作作为标签。桌前证据只取自活动本地控制台的默认输入桌面，要求最近 8 秒内有输入。它只能作为人在电脑旁的间接证据。程序不记录输入内容。

- 每类每小时最多保留 60 个读数，总计每类最多 720 个。有效期 14 天。稳定段至少持续 10 秒，相邻读数间隔不超过 5 秒。手动标记时序见[使用说明](PREVIEW.md)。
- 每分钟在稳定在场时评估。根据桌前信号偏弱一端、离开信号偏强一端估算区间，至少保持 5 dB 的阈值间隔。样本不足或两组过于接近时保留参数。调整返回阈值还需要独立的回来标记。
- 没有足够离开标记时，只有三个不同小时的新桌前记录都能回放出可修正的误离开，才会略微下调离开阈值。此路径最多比读取的桌面版基线低 4 dB。每轮至多调整 2 dB，两轮间隔至少 24 小时。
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

如需追加历史回放，在当前 PowerShell 会话中指定旧版导出的完整 CSV。该模式使用默认被动参数和每一轮的相对时间，只将原始 RSSI 当作输入。其他事件推进时钟。测试清理临时对照文件。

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
| Windows 后台与托盘 | 当前支持用户会话内的单设备被动 BLE，对照模式可与桌面版共存 |
| GPUI 与学习 | 已有设备切换、实时曲线、手动调参、学习与回退。仍需长时间实测和更多设备覆盖 |
| 后续验证 | 睡眠与断线恢复实机测试、多日信号漂移、按设备统计误判率与离开和返回耗时 |
| 系统集成 | 真实锁屏、登录组件及开机服务仍由原版承担，Rust 预览包不含这些组件 |
