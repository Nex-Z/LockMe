# LockMe 可行性调研

2026-12-24　｜　Windows 11、个人微软账户与本地账户　｜　文档和公开源码核对，尚无实机数据

## 结论

**建议先做手机端免安装的蓝牙检测原型，并从第一轮就测冷启动。** Windows 提供公开接口查询设备、锁定电脑，也允许第三方请求登录。能否靠近后直接进入桌面，还取决于两个独立条件。

1. 在用户尚未登录、手机处于熄屏状态时，电脑能否及时取得绑定设备的新信号，并可靠地区分桌前、隔壁房间和设备离线？
2. 在保持账户安全设置不变的条件下，Windows 能否接受可用的登录凭据并完成认证？没有找到仅凭普通蓝牙配对即可替代个人账户 PIN 或密码的受支持接口。

**保留原生登录选项，并不能保证自动解锁与手动登录有相同的安全性。** 如果设备靠近就足以触发有效凭据的自动提交，手机留在桌上、隔墙仍能连接或他人拿着手机时，电脑都可能放行。亮屏模式能减少一些意外触发，敲键盘的人仍可能是旁人。

| 首版目标 | 资料能支持到哪一步 | 仍需确认 |
| --- | --- | --- |
| Android 和 iPhone 免装配套 App | 有经典蓝牙服务查询及低功耗蓝牙监听两条候选路径 | 各机型锁屏后能否识别、返回延迟、手机和电脑增量耗电 |
| 手表独立触发 | 可对具体型号做兼容性验证 | 手表与手机保持连接时，电脑能否独立识别手表 |
| 离开锁屏、手动锁屏保护 | Windows 支持锁屏，LockMe 可自行管理策略 | 误锁率，短时断连，手动锁屏后是否被误解开 |
| 主动解锁、亮屏解锁 | 能区分屏幕状态，可分别决定何时发起请求 | 熄屏锁定时登录界面能否响应，系统是否要求确认 |
| 冷启动及重启后首次登录 | 服务可先于用户启动，凭据提供程序可参与登录 | 登录前蓝牙可用性、凭据来源、账户策略和免点击表现 |

## 蓝牙检测

### 电脑能看到什么

Windows 自带的动态锁会在配对手机信号变弱且电脑空闲时锁定电脑。微软标明当前只支持手机，信号强度（RSSI）阈值受环境影响。微软给出的预期是用户离开蓝牙范围后一分钟内锁定，未给出返回后的识别时延。[动态锁策略](https://learn.microsoft.com/zh-cn/windows/security/identity-protection/hello-for-business/hello-feature-dynamic-lock) · [Windows 登录选项](https://support.microsoft.com/en-us/accounts-billing/security/sign-in-options-in-windows)

| 信号来源 | 用法与限制 |
| --- | --- |
| Windows 设备状态 | 系统会缓存已配对设备。分别检查当前发现状态、连接状态和最近观测时间。系统只为部分协议提供信号强度，经典蓝牙设备信息结构没有 RSSI 字段。[Windows 设备属性](https://learn.microsoft.com/en-us/windows/apps/develop/devices-sensors/device-information-properties) · [经典蓝牙设备信息](https://learn.microsoft.com/en-us/windows/win32/api/bluetoothapis/ns-bluetoothapis-bluetooth_device_info_struct) |
| 经典蓝牙服务发现（SDP） | 对已绑定、在配对时验证过的服务发起定向空口查询，排除本地缓存。单次可能耗时数秒，查询结束会断开临时连接。这个断开事件不能计为用户离开。成功只表明当次可达，失败也可能是服务不可用。[微软 SDP 文档](https://learn.microsoft.com/en-us/windows/win32/bluetooth/bluetooth-and-wsalookupservicebegin-for-service-discovery) |
| 低功耗蓝牙（BLE）广播 | 如果能把近期广播可靠关联到绑定设备，可使用 RSSI 的进入阈值、离开阈值和超时过滤波动。广播停发、地址变化和远离都可能造成收不到数据。[微软 BLE 广播](https://learn.microsoft.com/en-us/windows/apps/develop/devices-sensors/ble-beacon) · [信号过滤参数](https://learn.microsoft.com/en-us/uwp/api/windows.devices.bluetooth.bluetoothsignalstrengthfilter?view=winrt-26100) |

建议把**可达**和**在桌前**分别记录。如果隔墙仍能查询成功，且没有可校准的强度信号，该设备只能用于较粗略的离开判断。设置中提供近、中、远和现场校准，不标注未经测量的米数。蓝牙技术联盟也指出，基于 RSSI 的距离估计精度有限。[Bluetooth SIG 测距原理](https://www.bluetooth.com/channel-sounding-tech-overview/)

### 不安装手机 App，各类设备能做到什么

- **Android 手机**默认不响应普通的经典蓝牙发现。配对后可对已知设备发起连接尝试。Android 支持 BLE 外设角色，也不能由此推断手机会持续发送可识别广播。[Android 设备发现](https://developer.android.com/develop/connectivity/bluetooth/find-bluetooth-devices) · [Android 蓝牙角色](https://source.android.com/docs/core/connect/bluetooth/ble)
- **iPhone** 可以在手机不安装“连接至 Windows”的情况下与微软手机连接配对，这为免安装提供了实例。Apple 会轮换 BLE 私有地址，配对双方可以利用交换的身份信息解析。LockMe 应验证 Windows 能否把当前信号关联到原配对设备，不能把扫描到的固定地址、名称当作身份凭据。[微软手机连接要求](https://support.microsoft.com/en-us/windows/apps/phonelink/phone-link-requirements-and-setup) · [Apple 蓝牙隐私](https://support.apple.com/guide/security/bluetooth-security-sec82597d97e/web)
- **两类手机的共同测试项**是免提配置文件（HFP）的服务记录。Apple 和 Android 都有相关支持。建议只测试 Windows 能否在手机熄屏时查到记录，不接管通话，也不申请通讯录、通知或消息权限。能否反复响应仍取决于具体手机。[Apple 支持的配置文件](https://support.apple.com/en-us/102842) · [Android 蓝牙服务](https://source.android.com/docs/core/connect/bluetooth/services)
- **手表**按型号认定。[Apple Watch](https://support.apple.com/en-us/109015) 和 [Pixel Watch](https://support.google.com/googlepixelwatch/answer/12651780) 的标准配对流程都面向手机。[Samsung Flow 手表解锁](https://www.samsung.com/us/support/answer/ANS10002631/)依赖配套应用。要把手表作为独立设备，必须实测手机留在桌上、只戴手表离开时，电脑能否分辨两者。无法区分时，不能把同一条手机信号重复计算为两台设备。

### 响应速度和功耗

建议优先监听现有连接事件，再按需启用被动 BLE 扫描。Windows 的 `None` 模式只接收系统已有的扫描结果，`Passive` 被动扫描，`Active` 会额外发请求并增加功耗。微软推荐让支持的蓝牙芯片承担部分过滤工作。以上是降低负载的依据，无法据此给出整机续航百分比。[扫描模式](https://learn.microsoft.com/en-us/uwp/api/windows.devices.bluetooth.advertisement.bluetoothlescanningmode?view=winrt-26100) · [主动扫描说明](https://learn.microsoft.com/en-us/windows/apps/develop/devices-sensors/ble-beacon) · [硬件建议](https://learn.microsoft.com/en-us/windows-hardware/design/component-guidelines/bluetooth)

优先选用事件通知，只有当前信号不足时才对已验证的设备做低频复核。SDP 查询有数秒开销。另一类 BLE 服务读写（GATT）遇到不可达设备且队列为空时，单个请求也可能等 7 秒才超时，排队还会更长。这个时间只适用于该类操作。多设备不要逐个排队阻塞登录界面。[GATT 连接与超时](https://learn.microsoft.com/en-us/windows/apps/develop/devices-sensors/gatt-client)

此前建议的 **3 秒靠近确认、20 秒离开延迟**只能先作为可调实验值。从人走到桌前到桌面可用，还包括等到第一条新信号、确认状态和系统认证的时间。[一项 Android BLE 实验](https://par.nsf.gov/servlets/purl/10127090)表明，检测延迟和功耗随无线环境、设备角色及设置而变。其测试使用旧款 Android 手机，不能换算为 Windows 电脑和当前机型的额外耗电。

## Windows 登录与解锁

**Windows 允许 LockMe 在系统登录界面增加一个选项。仅检测到手机或手表在附近，无法据此完成系统认证。** 微软推荐使用独立的 V2 凭据提供程序（Credential Provider，简称 CP）。它负责收集和提交凭据，由 Windows 本地安全机构（LSA）和认证包验证。保留系统已有的密码、PIN、人脸、指纹等选项，不包装或禁用原生提供程序。每个用户至少应有一种可独立使用的系统登录方式，确保 LockMe 故障时仍能进入电脑。[微软对第三方凭据提供程序的建议](https://learn.microsoft.com/en-us/windows/win32/secauthn/credential-providers-in-windows)

### 开机和锁屏对应不同的验证条件

- **开机后首次登录**指已在这台电脑上配置过的账户，在 Windows 启动后第一次进入桌面。此时[随用户登录启动的托盘程序](https://learn.microsoft.com/en-us/windows/win32/setupapi/run-and-runonce-registry-keys)尚未运行。可用[开机自动启动的 Windows 服务](https://learn.microsoft.com/en-us/dotnet/framework/windows-services/introduction-to-windows-service-applications)验证登录前能否识别配对设备。服务能启动，仍需实测蓝牙驱动、权限和配对信息是否已就绪。若出现 [BitLocker 启动前验证](https://learn.microsoft.com/en-us/windows/security/operating-system-security/data-protection/bitlocker/index)，须先完成该步骤。
- **锁屏后解锁**要恢复正确的现有会话。自 Windows 10 起，登录和解锁都可能使用 `CPUS_LOGON`，部分策略或会话仍会触发 `CPUS_UNLOCK_WORKSTATION`。需分别验证冷启动、锁屏和切换用户，确认目标账户与会话匹配。[Windows 登录与解锁场景](https://learn.microsoft.com/en-us/windows/win32/api/credentialprovider/ne-credentialprovider-credential_provider_usage_scenario)

**登录前需要单独测蓝牙。** [系统服务可以在无人登录时启动](https://learn.microsoft.com/en-us/windows/win32/cimwin32prov/win32-service)，但[蓝牙用户支持服务](https://learn.microsoft.com/en-us/windows/application-management/per-user-services-in-windows)随用户会话创建，部分 [GATT 接口](https://learn.microsoft.com/en-us/windows/apps/develop/devices-sensors/gatt-client)还可能请求交互授权。公开资料没有明确保证锁屏后可用的每条路径在冷启动时也可用。应分别检查服务能否访问配对记录、收到新广播以及取得实时 SDP 响应。

### 哪些账户值得验证

[微软 V2 样例](https://learn.microsoft.com/en-us/samples/microsoft/windows-classic-samples/credential-provider/)面向 Windows 8.1，演示用户输入密码后登录或解锁，未演示外部设备触发登录。[凭据源码](https://github.com/microsoft/Windows-classic-samples/blob/main/Samples/CredentialProvider/cpp/CSampleCredential.cpp)区分本地用户提供程序与其他身份提供程序，两条分支都使用密码。[提供程序源码](https://github.com/microsoft/Windows-classic-samples/blob/main/Samples/CredentialProvider/cpp/CSampleProvider.cpp)只取用户列表第一项，默认关闭自动登录。不能据此断言多用户或现代 Windows 各版本都已兼容。

| 账户和设备设置 | 对 LockMe 的影响 |
| --- | --- |
| 本地账户，有有效密码 | 样例明确演示这条路径。适合先用隔离测试账户验证开机登录和锁屏解锁。 |
| 个人微软账户（MSA），有密码且本机允许密码登录 | [Windows 用户属性文档](https://learn.microsoft.com/en-us/windows/win32/api/credentialprovider/nf-credentialprovider-icredentialprovideruser-getstringvalue)明确列出 MSA。结合样例的身份提供程序分支，可列为候选。需单独测试联网、离线及改密后的登录和解锁。 |
| MSA 在本机开启[仅允许 Windows Hello 登录](https://support.microsoft.com/en-us/windows/security/go-passwordless-in-windows) | 账户可能仍有密码，但此设备已停用密码登录。尊重现有设置，保留原生 Hello，不启用 LockMe 密码路径。 |
| MSA 已在[账户层面移除密码](https://support.microsoft.com/en-us/accounts-billing/security/how-to-go-passwordless-with-your-microsoft-account) | 没有可供该路径提交的密码。[Windows Hello PIN](https://support.microsoft.com/en-us/windows/security/change-or-reset-your-pin-in-windows)绑定设备，不能作为账户密码使用。 |

### 能否做到靠近就自动进入桌面

Windows 提供[自动尝试登录](https://learn.microsoft.com/en-us/windows/win32/api/credentialprovider/nf-credentialprovider-icredentialprovider-getcredentialcount)的接口，凭据提供程序也可以在[条件变化时通知登录界面](https://learn.microsoft.com/en-us/windows/win32/api/credentialprovider/nf-credentialprovider-icredentialproviderevents-credentialschanged)。系统负责选择默认凭据。微软还记录了 [Windows 10 仍会要求点击“登录”的情形](https://learn.microsoft.com/en-us/windows/win32/api/credentialprovider/nf-credentialprovider-icredentialprovidercredential-setselected)。验证时应分别记录是否需要唤起登录界面、选择账户、点击确认及最终认证结果。

**免输入仍需有效凭据。** 若采用样例的密码路径，且不让用户当场输入，就必须解决登录前从何处安全取得可复用密码的问题。单靠蓝牙在场信号无法解决这一点。[系统自动登录工具](https://learn.microsoft.com/en-us/sysinternals/downloads/autologon)会在启动时尝试登录指定账户，没有设备在场条件，并且本机管理员仍可能取得保存的密码。建议原型不保存密码，认证失败或状态不明时停止尝试，保留系统登录界面。

[Windows Hello 企业版的受信任信号解锁](https://learn.microsoft.com/en-us/windows/security/identity-protection/hello-for-business/trusted-signal-unlock)允许蓝牙作为第二因素，仍要求 PIN、指纹或人脸作为第一因素。旧版 [Windows Hello 配套设备框架](https://learn.microsoft.com/en-us/windows-hardware/design/device-experiences/windows-hello-companion-device-framework)的 API 从 Windows 10 版本 2004 起已弃用。

## 两种模式与多设备规则

以下是产品建议。两种模式和三种设备策略可以独立选择。先按账户绑定设备，再计算是否满足靠近条件。即使满足，仍由 Windows 完成认证。

- **主动解锁**模式下，只要电脑仍在运行，即使显示器熄灭，设备满足条件就尝试登录或解锁。冷启动时若设备已在附近，使用本次开机获得的新信号，不要求用户先走开再回来。
- **亮屏解锁**模式下，熄屏期间保持锁定，用户唤起屏幕后复核设备。若开机时已经亮屏，建议等用户首次操作。Windows 的[显示状态通知](https://learn.microsoft.com/en-us/windows/win32/power/power-setting-guids)只区分亮、暗、关，不能单独证明这次亮屏由用户触发。需要测通知点亮、外接显示器重新连接等情形。
- **从睡眠恢复**后丢弃待机前的在场结果，重新检测。现代待机会暂停桌面应用并限制第三方服务。首版不假定蓝牙能持续扫描或主动唤醒电脑。[微软现代待机文档](https://learn.microsoft.com/en-us/windows-hardware/design/device-experiences/integrating-apps-with-modern-standby)

| 策略 | 允许发起解锁的条件 | 手机留桌上，只戴手表离开 |
| --- | --- | --- |
| 任意设备 | 至少一台已绑定设备有新的在场证据 | 手机仍在，电脑可能不锁 |
| 全部设备 | 每台指定设备都在有效时间内确认在场 | 手表持续离开后锁屏，手表没电也会影响解锁 |
| 指定主设备 | 主设备在场，辅助设备不能替代主设备 | 选手表为主设备时会锁，选手机时可能不锁 |

**离开与异常。** 建议每台设备分别记录在场、离开、未知。信号过期或蓝牙关闭时标为未知，未知设备不能满足解锁条件。整体条件持续不满足时按可配置延迟锁屏，短暂波动不立即触发。系统锁屏接口要求交互桌面，建议由当前用户会话中的程序发起，随后检查会话事件确认结果。[LockWorkStation](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-lockworkstation)

**手动锁屏。** [会话事件](https://learn.microsoft.com/en-us/windows/win32/termserv/wm-wtssession-change)报告锁定及会话编号，未提供区分 Win+L 与其他来源的字段。建议默认对来源不明的锁定暂停自动解锁，直到确认离开并重新靠近，或用户手动登录。仅超时、蓝牙重启或亮屏不解除暂停。

## 建议的实机验证顺序

以下轮次是首轮实验建议，尚未执行。先记录“此刻会不会锁屏或解锁”的判断，不操作日常账户，不保存密码。

| 试验 | 方法 | 记录与决策 |
| --- | --- | --- |
| 1. 冷启动与锁屏 | 选一台 Android 和一台 iPhone，各测已在场、开机后才靠近、始终不在场。比较冷启动、重启、注销和锁屏。 | 记录服务启动、蓝牙就绪和收到首个新信号的时刻。若只有用户登录后才有新证据，首次登录需求仍未解决。 |
| 2. 误判与速度 | 手机熄屏放口袋，每台至少往返 30 次。加入隔墙、同名设备、手机留桌、手表离开、蓝牙关闭、电脑睡眠恢复、手动锁屏。 | 分别统计靠近和离开的中位耗时、95% 分位耗时、漏检、误锁和误解锁判断次数。出现误解锁判断就暂停该组合的自动解锁验证，先查原因。 |
| 3. 功耗 | 同设备同场景下，对照蓝牙开启但 LockMe 关闭、只监听、监听加低频复核。每组连续 8 小时，轮换顺序并重复。 | 电脑记录平均额外功率及唤醒次数，手机和手表分别比较额外掉电百分点。报告环境和波动范围，低于测量分辨率时标记为无法分辨。 |
| 4. Windows 认证 | 在可恢复的隔离测试环境中分别测试本地账户和个人微软账户。交叉测试两种解锁模式、两种屏幕状态、断网、凭据失效、用户切换、服务异常和原生登录。 | 区分仅能显示入口、可发起请求、须点击确认、完全自动进入正确桌面四种结果。明确凭据来源及安全代价后，再评估是否适合启用。 |

最先需要回答的是冷启动时能否认出手机，以及目标账户允许怎样的认证。若其中一项不成立，离开锁屏和手动登录仍可独立使用，但不能将它们计为完成首次自动登录。
