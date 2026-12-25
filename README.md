# LockMe

**离开电脑时，让 Windows 自动锁屏。** 在 Windows 中配对一台能持续广播的手机或手表即可开始测试，无需手机端 App。桌面版基于 Rust、Windows 原生蓝牙接口和 GPUI。

[下载 Windows 11 x64 测试版](https://github.com/Nex-Z/LockMe/releases/tag/v0.11.0-beta.2) · [使用指南](rust/GUIDE.md) · [源码构建](rust/README.md) · [测试记录](rust/VERIFICATION.md) · [安全与恢复](SECURITY.md)

![LockMe 实时面板，使用虚构设备和合成信号](rust/panel-demo.png)

## 三步试用

1. 完整解压 ZIP，双击 `lockme-host.exe`。在左上角点「设备」，选择一台已配对的手机或手表。新设备默认仅模拟，校准可选。
2. 先让手机熄屏并留在桌上，点「蓝牙信号」查看最长广播间隔。再带手机离开并返回，观察曲线、状态和历史记录。离开和返回阈值可以单独固定或学习。
3. 确认效果合适后，点「锁屏与解锁」，选择「离开锁屏 · 手动登录」。关闭面板后仍会检测，托盘菜单可以暂停 15 分钟或彻底退出。

**主动解锁、亮屏解锁和首次开机登录均为实验功能。** 蓝牙信号无法证明本人在场。组件未签名，真实账户登录和冷启动尚未完成端到端验收。仅在有独立登录和恢复方式的测试环境中尝试。桌面暂停、退出和切回模拟都不会关闭单独配置的开机服务。

升级前请保留安装登录组件时使用的原发行包。旧版和 Rust 版可以对照检测，同一时刻只让一个版本接管保护。详见[升级和恢复](rust/GUIDE.md#升级和恢复)。

<details>
<summary>查看旧版 Windows 桌面程序 v0.8.1 的说明</summary>

以下为 [v0.8.1](https://github.com/Nex-Z/LockMe/tree/v0.8.1) 的 WPF 版文档。

**用已配对手机的蓝牙信号，让 Windows 在你离开时自动锁屏。** 无需手机端 App。可以先在模拟模式观察信号和误判，再决定是否启用真实锁屏。

Windows 11 x64 · .NET 10 / WPF · C++ · v0.8.1

[使用指南](docs/usage.md) · [构建与测试](#从源码构建) · [开机检测](boot/README.md) · [安全与隐私](SECURITY.md)

![LockMe 模拟走动测试。信号从桌前的强信号降到离开阈值以下，随后回升，曲线上标有模拟锁屏和模拟解锁。](docs/dashboard.png)

*截图使用合成设备和测试样本。橙色标记是模拟锁屏，绿色标记是模拟解锁。*

## 先试一圈

1. 在 Windows 中配对手机，打开 LockMe，选择对应设备。新设备默认使用「仅模拟」。
2. 点击「开始检测」，观察手机熄屏后能否持续收到广播。带着手机离开，再回到桌前。标记离开和返回可以对照判断延迟。
3. 确认结果符合预期后，在模式菜单选择「离开时锁定 Windows」和「手动登录」。看到「保护中」后，离开且电脑空闲满 15 秒才会请求锁屏。

手机、手表和不同厂商的蓝牙实现差异很大。配对成功不保证设备一直广播，也不保证地址保持不变。先验证自己的设备和使用环境。

## 功能与限制

| 功能 | 行为 |
| --- | --- |
| 在场检测 | 默认被动监听 BLE 广播。可选经典蓝牙混合查询、信号校准和按设备学习阈值。 |
| 离开锁屏 | 结合持续弱信号、广播静默和电脑空闲时间。手动 Win+L 后保留手动登录。 |
| 返回解锁 · 实验性 | 主动模式在设备稳定返回时尝试验证。亮屏模式会等待手动亮屏，屏幕始终亮着时可直接尝试。 |
| 开机登录 · 实验性 | 另行授权后，开机服务最多检测 60 秒。仅在本机登录界面就绪且绑定设备满足条件时尝试一次。 |
| 日常运行 | 支持系统托盘、登录启动、历史记录、CSV 导出和按天清理日志。 |

> [!WARNING]
> 蓝牙接近无法证明操作者的身份。手机留在桌上、隔墙信号或伪造广播都可能让他人进入桌面。建议优先使用离开锁屏和 Windows 原生登录。
>
> 自动登录需要单独安装未签名的实验性登录组件。长期授权会在本机加密保存 Windows 账户密码，本机管理员仍可能取得密码。保留可独立使用的系统登录方式。阅读[授权范围与撤销步骤](SECURITY.md)后再决定是否启用。

密码路径面向本地账户和允许密码登录的个人微软账户。PIN 只用于 Windows 原生手动登录。驱动、账户策略及 Windows 额外确认都可能影响自动登录。开机路径仍需在目标机器重启验证。

## 从源码构建

使用 Windows 11 x64、PowerShell 7、.NET 10 SDK 和 x64 MinGW-w64。确保 `g++.exe` 在 PATH 中，目标为 `x86_64-w64-mingw32`。首次构建需要下载 NuGet 依赖及校验过的微软 SDK 接口头文件。

```powershell
git clone https://github.com/Nex-Z/LockMe.git
Set-Location LockMe
git switch --detach v0.8.1
$ErrorActionPreference = 'Stop'
& .\native\Build.ps1
& .\boot\Build.ps1 -Test
dotnet publish .\src\LockMe.csproj -c Release -r win-x64 --self-contained false -p:PublishSingleFile=true -p:DebugType=None -o .\dist
```

运行 `dist\LockMe.exe`，保留同目录的 `boot\LockMe.Boot.exe`。目标机器需要 .NET 10 x64 桌面运行时。发布桌面端时会嵌入已构建的登录组件并记录服务文件校验值。若只编译桌面项目，相应组件可能缺失。构建不会注册服务或登录组件。

### 运行检查

```powershell
dotnet run --project .\tests\LockMe.Tests.csproj -c Release
dotnet run --project .\tests\LockMe.Tests.csproj -c Release -- --ui
& .\native\Build.ps1 -Test
```

桌面测试覆盖信号判定、自动学习、历史记录和模拟会话。可选的 `--ui` 会枚举配对设备、检查本机会话并测试被动监听，在独立目录生成模拟截图。原生检查需要可识别的本地交互账户。测试不会安装组件、真实锁屏或尝试登录。

## 代码导航

| 目录 | 主要职责 |
| --- | --- |
| [src](src) | 桌面、蓝牙采样、[在场判定](src/Presence.cs)、[锁屏条件](src/LockCoordinator.cs)和本地数据 |
| [boot](boot) | 登录前的短时检测服务与独立测试 |
| [native](native) | Windows V2 Credential Provider、构建脚本与离线检查 |
| [tests](tests) | 测试数据、界面检查和本地 CSV 回放 |

进一步阅读 [贡献指南](CONTRIBUTING.md) 和 [早期可行性调研](docs/feasibility.md)。调研记录的是原型前的探索，当前行为以使用指南和代码为准。

</details>
