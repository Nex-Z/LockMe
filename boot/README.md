# 开机蓝牙自检与指定设备检测

启用后，Windows 在系统启动时启动一次 `LockMe.Boot`。它不依赖用户桌面，适合排查蓝牙驱动慢、登录前监听权限不足和收不到广播。Windows 的启动顺序和本机驱动会影响运行时间，不能保证在快速登录前已经收包。[Windows 服务自动启动](https://learn.microsoft.com/en-us/windows/win32/services/automatically-starting-services)

安装时可选普通自检或检测选中的配对设备。V0.8 还支持向单独授权的 Windows 登录组件提供一次短时的靠近结果。服务只观察蓝牙信号，不接触账户密码。实际验证身份由 Windows 负责。桌面程序在用户登录后独立开始检测。

## V0.8 的开机检测

只安装普通自检或 V0.7 指定设备检测，均不会生成实时结果。用户另外选择持久授权并关联设备时，V0.8 服务按本机授权编号匹配该设备。手动启动服务、恢复失败的服务或发生会话切换后，不提供实时结果。[Windows 服务启动原因](https://learn.microsoft.com/en-us/windows/win32/api/winsvc/nf-winsvc-queryservicedynamicinformation)

- 只有指定设备的实际强信号才计入。至少两次有效读数、平滑值和完整确认时长都达标，并且最新原始读数仍达标，才生成一次实时记录。记录最多有效 5 秒，从最后一次达标采样算起。历史自检结果不会重复使用。
- 登录组件尚未就绪时继续采样。服务要求就绪记录中的会话号、授权编号与本次检测一致，系统运行时长和 UTC 时间均在过去 5 秒内，且记录产生于本次服务启动后。就绪信号不会延长蓝牙读数有效期。等待期间读数失效或变弱，必须从头确认靠近。启动时控制台尚未分配的，首次取得有效编号后固定该会话。
- 服务能查看的会话可能受权限限制。登录组件必须独立检查本机控制台、未登录状态、用户范围及时间，拒绝其他账户会话、锁屏和远程场景。发生会话变更、休眠或服务停止时，服务会取消检测并清理实时记录。[Windows 会话枚举权限](https://learn.microsoft.com/en-us/windows/win32/api/wtsapi32/nf-wtsapi32-wtsenumeratesessionsw)
- 每轮使用一个全新的易失注册表子键，消费记录后保留空键以防同次启动再次发布。Windows 快速启动可能保留此键。首次测试请使用「重启」，避免使用关机再开机。[Windows 易失注册表键](https://learn.microsoft.com/en-us/windows/win32/api/winreg/nf-winreg-regcreatekeyexw)

## 使用

在 LockMe 的设置里选择安装或卸载开机服务，Windows 会显示管理员确认。安装成功后下次开机才执行。查看最近结果时请核对日期。系统服务管理器里显示“已停止”是一次自检结束后的正常状态。

- 最多检查 7 次适配器，重试间隔依次为 2、3、5、8、12、15 秒。检查总预算为 60 秒。
- 普通自检启动被动监听后，最多采样 12 秒或 16 条广播。收到 Windows 会话登录通知也会结束。不请求配对或主动扫描，不改变蓝牙开关。[Windows BLE 广播](https://learn.microsoft.com/en-us/windows/uwp/devices-sensors/ble-beacon)
- 指定设备模式在收到用户登录通知或用完 60 秒预算时结束。V0.7 自检在确认靠近时即可提前结束。V0.8 开机登录的等待、检测与交付共用 60 秒。沿用安装时的返回阈值、时间窗和确认时长，至少需要两次强信号。整个设备的多个配对端点合计每秒最多计一个有效样本。更换设备或要同步新参数时，需移除并重新安装服务。
- `Ready` 表示监听器启动成功。只有 `Packets > 0` 才表示收到了附近的广播，数量包含重复包。未收到包无法判断某部手机是否在场。
- `AdapterOnly` 表示检测到适配器，但 BLE 监听未就绪。系统会话的权限或驱动初始化可能导致此情况。WinRT 不可用时会尝试打开本机蓝牙适配器句柄。[BluetoothFindFirstRadio](https://learn.microsoft.com/en-us/windows/win32/api/bluetoothapis/nf-bluetoothapis-bluetoothfindfirstradio)

## 部署与验证

开发机需要 Windows x64、.NET 10 SDK。先在项目根目录执行 `./boot/Build.ps1 -Test`，再构建桌面端以记录配套文件的 SHA-256。将 `boot/bin/publish/LockMe.Boot.exe` 放在桌面程序旁的 `boot` 子目录中。目标机器需要 .NET 10 x64 运行时。

构建脚本用模拟适配器、内存权限规则和无效参数验证发布文件。不会安装、启动服务、访问真实蓝牙或写入注册表。真实安装、启动时序与会话 0 的蓝牙能力仍需在目标机器验证。

桌面程序校验配套文件后，通过管理员确认执行内置安装器的 `--install`、`--install-target` 或 `--uninstall`。目标固定为 `%ProgramFiles%\LockMe.Boot\LockMe.Boot.exe`。安装器拒绝覆盖已有同名服务或目录，升级前请先卸载。卸载会核对目标程序和服务账号，保留目录中的其他文件。服务停止且服务句柄关闭后，Windows 会一并删除服务键及其子项。[Microsoft 删除服务说明](https://learn.microsoft.com/en-us/windows/win32/api/winsvc/nf-winsvc-deleteservice)

## 数据与隐私

服务使用 [LocalService](https://learn.microsoft.com/en-us/windows/win32/services/localservice-account)、[受限服务 SID](https://learn.microsoft.com/en-us/windows/win32/api/winsvc/ns-winsvc-service_sid_info) 和 `SeChangeNotifyPrivilege`。注册表根路径为 `HKLM\SYSTEM\CurrentControlSet\Services\LockMe.Boot`。

- `Parameters\Snapshot` 仅保存最近一次结果。字段为状态、UTC 时间、检查耗时、尝试次数、广播数量及首包耗时。指定设备模式还包括有效样本数、阈值、是否确认靠近和首次确认耗时。耗时从自检开始计算，单位为毫秒。普通自检结果允许本机用户只读，指定设备结果仅安装账户、管理员与 SYSTEM 可读。服务 SID 仅能写入此子键的值。
- `Target\Binding` 仅在指定设备模式创建，包含 1 至 8 个配对端点的地址摘要、安装时的判定规则和可选的授权编号。仅服务 SID、管理员与 SYSTEM 可读。地址摘要使用与桌面程序一致的 SHA-256，仍属于可关联数据。服务未保存原始地址、设备名称、广播内容或密码。设备地址轮换可能导致匹配失败。
- `Runtime\LoginReady` 供登录组件报告就绪，仅允许 SYSTEM 和管理员写入。服务 SID 只能读取父键中的值和创建子键。`Runtime\Current\LiveNear` 是本次启动的一次易失实时结果。两种记录均为 40 字节二进制，包含各自的标记、控制台会话号、系统运行时长、UTC 时间和授权编号。普通用户、其他服务账户和桌面程序没有读取权限。
- 授权检测的 `Snapshot` 可附带 `Delivery`。其中 `NoLoginUI` 表示曾检测到靠近，但没等到登录界面就绪。`Published` 表示结果已发出，是否被取用尚不确定。`Consumed` 表示对端已删除实时结果，是否登录成功仍以 Windows 返回为准。`Expired` 表示记录到期前未被取用。`Unavailable` 表示无法安全核验或交付。
- 指定设备安装需在同一 Windows 账户下确认管理员权限。桌面程序通过会话内的一次性[共享内存](https://learn.microsoft.com/en-us/windows/win32/memory/sharing-files-and-memory)传送选项，命令行只附带随机编号。预设服务命令行不含安装参数。
