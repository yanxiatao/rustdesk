# UU 功能补齐与验收

本轮面向 Windows x64 被控端和 Android arm64 主控端。保留当前个人版配对、设备管理、唤醒、文件传输、端口映射和无线副屏；C8 继续转发会话密文，不需要部署新的服务端。

对照来源：[UU 官方应用说明](https://apps.apple.com/cn/app/id1642306791)。本轮只覆盖下表项目，虚拟麦克风、自定义隐私屏、其他平台扩展留在后续清单。

## 本轮功能

| 项目 | 入口与实现行为 | 实机验收 |
| --- | --- | --- |
| 画中画 | Android 远控“更多”提供手动进入和后台自动小窗开关，自动进入默认关闭；系统不支持时隐藏入口。小窗只预览，返回全屏继续同一会话。 | 延后 |
| 多会话终端 | 个人设备菜单的“终端”进入标签页；各终端独立新增、切换和关闭，共用已有连接。可选择退出后保留会话，重连读取服务端保留的终端。 | 延后 |
| 超级屏 | Windows x64 个人版使用 VirtualDrivers 的高刷虚拟屏。超级屏与无线副屏共用模式选择器，切换后核对 Windows 返回的桌面模式与目标信号。 | 已离线验证，实际显示及串流待验收 |
| 触控布局 | Android “更多 → 游戏按键”。键鼠和 Xbox 预设可复制、创建、重命名、删除；编辑模式拖动控件，点控件调整动作、大小和透明度，点保存后按设备保存在本机。 | 延后 |
| 宏 | 游戏按键的方案菜单可编辑宏，支持按键、组合键、鼠标按钮、Xbox 按钮、等待和有限次数重复；宏按钮启动，停止按钮取消。 | 延后 |
| 原生手柄 | 游戏按键栏开启外接手柄；按钮、摇杆和扳机经加密会话发送，Windows 创建虚拟 Xbox 360 手柄，最多四个槽位。支持设备可用的振动回传。按钮保留按下、抬起边沿，摇杆状态最多每 8 ms 合并发送一次。 | 延后，需要 ViGEmBus 及真实手柄 |
| Android 视频路径 | 按设备能力选择 H.264/H.265 的 MediaCodec → Surface → Flutter Texture；不支持的格式使用原有 RAM 解码路径。“视频解码方式”可显式选择原有路径，下次连接生效。 | 延后，需要手机 |

游戏控件和超级屏入口要求 Windows 被控端公告相应会话能力，旧被控端不会显示入口。两端客户端应一起更新。

## 驱动与输入边界

Windows 虚拟手柄使用 [ViGEmBus 1.22.0 官方最终版](https://github.com/nefarius/ViGEmBus/releases/tag/v1.22.0)，客户端依赖固定为 `vigem-client 0.1.4`。ViGEmBus 已停止维护；本轮不安装驱动、不请求管理员权限、不修改驱动签名设置。缺驱动时显示错误和官方下载入口，不把原生手柄静默改成键鼠映射。

触控、宏和手柄按会话管理输入。取消、失焦、进入小窗、切换设备、权限撤销和断连会释放输入；Windows 在失去输入权限或关闭连接时销毁该连接的虚拟手柄。仅观看会话不能使用这些输入能力。

超级屏复用已有虚拟屏驱动和会话独占索引，维持驱动原有总容量；槽位不足时报告错误。驱动失败直接报告错误；不修改物理显示器的分辨率或刷新率。

## 性能口径

新路径把压缩视频包通过 JNI 送给原生解码线程，直接把解码结果交给 Flutter 管理的 Surface，避免该路径逐帧进行 CPU RGB 转换和 Dart 像素图像创建。输入队列有界；保持压缩帧解码顺序，过时的已解码输出可跳过显示。手动帧率上限和中继限制保持原有策略。

连接详情显示实际解码器、渲染路径、Surface 输出帧率和“解码至输出”耗时。输出帧率来自系统 Surface 回调，不代表设置帧率或手机屏幕刷新率；耗时从压缩包提交至系统报告 Surface 输出计算，不是跨设备端到端延迟。编码器能力声明也不作为实测吞吐。

硬解运行失败会记录日志并显示错误，不自动切换解码器。用户可显式选择原有路径后重新连接。Android Activity 被系统销毁并重建的场景仍需实机检查，不宣称支持无感续接。

本轮没有手机性能实测，因此不报告帧率、延迟、CPU 或功耗改善百分比。后续应在相同手机、同一画面和同一网络下比较原有路径与新路径，分别记录 1080p/60、2K 高刷、4K 和真彩场景，并区分 P2P 与中继。

## 本轮回归面

以下列出本轮必须改动的已有文件及运行路径。核对基准是开始本轮时的工作区快照，保留此前未提交的功能修改。

| 已有文件 | 改动的运行路径与必要性 |
| --- | --- |
| `Cargo.toml`、`Cargo.lock` | 仅给 Windows 个人版固定引入 ViGEm 客户端依赖；其余锁定依赖保持原选择。 |
| `libs/base/protos/message.proto` | 增加个人版会话消息，承载经过校验的手柄、虚拟屏指令与回复；不修改 `hbb_common` 子模块。 |
| `src/personal.rs` | 注册独立会话协议和 Windows 手柄模块。 |
| `src/ui_session_interface.rs` | 复用 Flutter 选项桥接发送个人版命令，不保存命令为配置，不新增 FRB 生成接口。 |
| `src/server/connection.rs` | Windows 个人版公告能力、接收授权后的指令，并在撤销键鼠权限和断连时释放手柄。 |
| `src/virtual_display_manager.rs` | 新增会话超级屏的模式设置、实际模式查询和显式移除；原有虚拟屏创建入口保持原实现。 |
| `src/client.rs` | 仅 Android 个人版接入纹理解码分支及重置；格式切换时结束旧 RGB 输出，避免旧帧覆盖纹理。 |
| `src/client/io_loop.rs` | 分发个人版状态回复，把实际渲染计数传给 Android 视频路径。 |
| `libs/scrap/src/common/codec.rs` | 读取 Android 原有解码器的实际名称，供连接详情显示。 |
| `flutter/lib/models/model.dart` | 接收纹理与统计事件，使移动画面的缩放、光标和关闭时视口保存支持纹理；RAM 图像路径仍保留。 |
| `flutter/lib/common/widgets/overlay.dart` | 显示实际解码器、渲染路径、输出帧率和输出耗时。 |
| `flutter/lib/common/widgets/toolbar.dart` | 有相应能力和输入权限时显示超级屏菜单。 |
| `flutter/lib/common.dart` | Android 个人版终端入口使用标签页容器，其他终端入口保持原选择。 |
| `flutter/lib/mobile/pages/terminal_page.dart` | 增加可选终端 ID、关闭和保留会话回调，使各标签独立操作；原调用保留默认行为。 |
| `flutter/lib/models/terminal_model.dart` | 把已有保留会话列表通知移动标签页，保留桌面恢复逻辑。 |
| `flutter/lib/mobile/pages/remote_page.dart` | 个人版接入触控布局、宏、画中画、解码方式选择及纹理绘制；生命周期变化时释放输入。 |
| `flutter/android/app/src/main/kotlin/com/carriez/flutter_hbb/MainActivity.kt` | 个人版资源开关下接入原生视频、手柄和画中画委托，以及必要的生命周期释放。 |
| `flutter/android/app/src/main/kotlin/ffi.kt` | 所有新增 JNI 声明放在 `ffi.FFI`，避免自定义包名破坏链接。 |
| `flutter/android/app/src/main/AndroidManifest.xml` | 声明振动权限，个人版开启系统画中画能力。 |
| `personal/README.md` | 链接本轮功能及验收说明，无运行时变化。 |

实现逻辑集中在新增的个人版会话、手柄、Android Surface、触控布局、终端容器和超级屏模块中。未开启个人版的原有解码与输入路径不经过这些模块。本轮未增加 Web 运行时实现。

## 离线验证与交付

- 19 个 Flutter 用例通过：游戏输入、办公控件、设备字段、开机服务设置、终端生命周期和传输统计。新增的三个游戏输入用例覆盖重叠控件释放、取消宏、手柄短按边沿和配置复制。
- 1 个 Rust 个人版会话协议用例通过，验证命令边界和消息往返。
- Windows 个人版 Rust release、Flutter release 和 MSI 构建通过；非个人版 `flutter,hwcodec,vram` release 检查通过。
- Android arm64 Rust release、Kotlin 及调试 APK 构建通过。Dart 分析无 error；保留已有的 `common.dart` 未使用导入 warning，及弃用 API、风格 info，未扩大范围清理。
- MSI 已核对产品名、升级代码和原生 DLL 大小。APK 已核对包名 `com.carriez.flutter_hbb.personal`、实际版本号 `4091`、仅 `arm64-v8a`、原生库哈希及与 `4090` 相同的签名证书；完成对齐和签名验证。未安装两端软件。

交付文件：

- [Windows x64 MSI](../target/personal-win-dist/RustDeskPersonal-x64-uu-features.msi)
- [Android arm64 调试 APK，4091](../target/personal-android-dist/RustDeskPersonal-arm64-debug-4091-uu-features.apk)
- [安装包 SHA-256 与核验记录](../target/uu-round-artifacts.json)，每个安装包旁另有 `.sha256` 文件。

验证日志位于 `target/uu-round-flutter-tests-final.log`、`target/uu-round-rust-tests.log`、`target/uu-round-dart-analyze-final.log`、`target/uu-round-windows-native-final.log`、`target/uu-round-upstream-check.log`、`target/uu-round-windows-ui-final.log`、`target/uu-round-windows-msi-final.log`、`target/uu-round-android-native-final.log` 和 `target/uu-round-android-package-final.log`。

手机操作、驱动安装、管理员权限和跨设备性能验收均按用户要求延后；构建与逻辑验证不能替代这些验收。

## 4097 手机游戏鼠标与键盘

连接支持扫描码的 Windows 被控端后，可在 Android 个人版会话中使用以下入口。

| 操作 | 用法 |
| --- | --- |
| 游戏转视角 | 点会话底部的鼠标图标，选择「鼠标模式」，勾选「相对鼠标模式」。单指滑动会发送移动距离，抬手换个位置可以接着转。这个开关可以单独使用。 |
| 长按和组合键 | 点会话底部键盘图标，选「按键直发」。例如按住 W 前进，再用另一根手指按住 Shift，松开时两个键分别释放。「更多 → 游戏按键」中的键鼠布局也使用扫描码。 |
| 输入中文 | 在同一个键盘菜单选「文字输入」，使用手机输入法选词或输入整段文字。 |
| 外接键鼠 | 远控画面获得焦点后，蓝牙或 USB 键盘可直接发送按下和松开。开启相对鼠标模式后，外接鼠标使用 Android 交给应用的移动量，系统指针到屏幕边缘后的表现仍取决于设备。 |

**运行路径和改动范围**

- `flutter/lib/mobile/widgets/gesture_help.dart` 独立显示相对鼠标开关。`flutter/lib/common/widgets/remote_input.dart` 处理手指滑动、双击拖动和外接鼠标的相对移动。`flutter/lib/models/input_model.dart` 负责把这些位移和按键修饰状态交给现有会话通道。
- `flutter/lib/mobile/pages/remote_page.dart` 接入手机键盘菜单、会话焦点及退出清理。`flutter/lib/mobile/widgets/personal_keyboard_panel.dart` 处理屏上各键的触点。`flutter/lib/models/personal_session.dart` 协调屏上键盘、外接键盘和游戏布局共同按住的键。
- `src/flutter_ffi.rs` 为 Android 个人版连接支持映射模式的 Windows 会话选择物理键映射。`src/ui_session_interface.rs` 和 `src/keyboard.rs` 将屏上键的 USB HID 编号映射到 Windows 扫描码并区分按下和松开。已有 Windows 接收端支持这些键盘和相对鼠标消息，本次修复只需更新手机安装包。

**离线验证**

- Flutter 全套通过 212 项、跳过 2 项。鼠标用例从手势控件一直检查到会话发送接口，覆盖边缘短滑、双击拖动取消和外接鼠标移动。键盘组件用例以两个合成触点同时按住 W 和 Shift 500 毫秒，并检查松手和面板移除时发送的松键事件。外接键盘另测了失焦释放。[全量测试日志](../target/personal-phone-input/flutter-full.log)
- 在宿主机使用项目的键码映射和消息序列化库，对 WASD、空格、Esc、Enter、Tab、F1、左 Shift、右 Ctrl 和左方向键分别验证按下、松开的协议往返。[12 键协议记录](../target/personal-phone-input/scan-wire.log)
- 4097 修正后，项目 Rust 单测通过，覆盖 W、左 Shift、扩展方向键、Pause 的独立按下和抬起，以及空编号、错误编号与未映射键码。[Rust 测试日志](../target/personal-phone-input/rust-map-final.log)
- 本次验证范围为宿主机上的自动化测试及安装包核验。Android 输入法实机行为、外接鼠标在本机屏幕边缘的连续移动和具体游戏接收输入的效果仍待设备验证。

4096 的回归测试发现，底层映射表会为表示「没有按键」的 USB 编号 0 返回 Windows 按键。4097 在外接键盘和屏上按键的扫描码转换中丢弃空编号、键盘错误报告以及无法映射的键码，保留 Pause 的单独处理。

[4097 安装包](../target/personal-phone-input-dist/RustDeskPersonal-arm64-4097.apk) 采用 release AOT 构建，沿用 4095、4096 的个人版调试签名证书。已核对版本号、arm64-v8a 架构和包内原生库，并通过 16 KiB ZIP 对齐检查。[SHA-256](../target/personal-phone-input-dist/SHA256SUMS.txt) · [4097 安装包核验记录](../target/personal-phone-input/android-4097/apk-verification.json)

打包使用当前工作区。该包也包含同时开发的个人设备解绑确认、旧主机 ICE 直连等待时限、终端打开调用与默认 FPS 读取调整。[构建时工作区记录](../target/personal-phone-input/android-4097/worktree-release-snapshot.json)

## 4098 内置按键直发键盘

在有键盘控制权限的 Android 个人版 → Windows 会话中，点底部工具栏的 **按键直发** 即可打开内置键盘。按住 W，再用另一根手指按住 Shift，两个键分别发送按下与松开。字母、数字、方向键、修饰键、Esc 和 F1–F12 都能直接点按。再次点 **按键直发** 或面板的收起按钮可关闭键盘。旁边的键盘图标直接打开手机输入法，用于中文选词或输入整段文字。

手机竖屏较窄时，底栏会排成两行，两个键盘入口和「更多」仍可直接点按。横屏时面板按远控画面实际剩余高度排布键位。需要输入大写字母时可以按住 Shift 再点字母；内置键盘没有同步显示 Windows 的 Caps Lock 状态。

本轮运行路径涉及两份 Dart 文件。`flutter/lib/mobile/pages/remote_page.dart` 负责入口、控制权限、会话焦点和面板切换。`flutter/lib/mobile/widgets/personal_keyboard_panel.dart` 负责工具栏排布和键盘高度。按键发送沿用 4097 的扫描码链路。

Flutter 全套通过 213 项、跳过 2 项。组件测试在 320 × 640 的视口验证入口可直接点按，在 500 × 190 的横屏视口验证首行 Esc、末行 PgDn 各自发送按下和松开，并核对面板关闭和切换键盘。沿用宿主机离线验证，实际手机上的触感和具体游戏接收输入的结果仍待设备验证。[测试日志](../target/personal-ime-review/flutter-full.log)

[Android arm64 4098 安装包](../target/personal-phone-input-dist/RustDeskPersonal-arm64-4098.apk) 已核对包名、版本号和 16 KiB ZIP 对齐。签名证书、DEX 与 Rust 原生库均与 4097 一致，两份更新的 Dart 文件已编入本次 Flutter AOT。[SHA-256](../target/personal-phone-input-dist/SHA256SUMS.txt) · [核验记录](../target/personal-phone-input/android-4098/apk-verification.json)

## 4099 手机悬浮控件与 Windows 超级屏

在 Android 远控会话点底栏的鼠标图标，进入「鼠标模式」。取消「鼠标滚轮」隐藏右侧的上下箭头和中键，取消「显示虚拟摇杆」隐藏左侧圆盘。取消「显示虚拟鼠标」可同时隐藏整组控件。开关保存在手机本地，再次连接仍生效。关闭摇杆后，仍可用相对鼠标模式滑动远控画面来转动视角。

旧 Windows 被控端的控制 DLL 位于程序安装目录。复现时，在程序使用的 DLL 搜索策略下，仅按文件名加载得到 Windows 错误 126；按安装目录的绝对路径加载同一个文件，成功找到 `create_device` 等五个导出。新的 Windows 客户端按可执行文件位置定位控制 DLL。[离线复现记录](../target/personal-screen-repair/installed-loader.json)

对原先没有虚拟显示驱动的主机，个人版 MSI 包含 Amyuni Technologies Inc. 的 USB Mobile Monitor x64 驱动，并保留供应商的原始许可和使用说明。首次开启超级屏可选 1920×1080、60 Hz。Windows 根据该虚拟显示器枚举模式；尺寸受支持但刷新率不匹配时，手机会收到该尺寸可用的刷新率。Amyuni 同时只供一个超级屏或无线副屏会话使用。已有其他 Amyuni 显示器时会提示冲突；已经启用且受系统信任的 RustDesk IDD 仍可使用原来的自定义模式。

安装个人版 MSI 后，打开 Windows 应用的 **设置 → 常规 → 虚拟显示驱动**。页面先查询本机即插即用设备状态；显示「未安装」时可点 **安装驱动** 并确认管理员提示。安装成功会显示「已安装」；需要重启时会单独提示。补装只准备驱动，随后可在手机会话里开启超级屏。已授权的超级屏会话也可在已安装的 Windows 服务具备权限时首次准备驱动。

**本轮改动的运行路径**

| 文件 | 调整 |
| --- | --- |
| `flutter/lib/consts.dart`、`flutter/lib/models/model.dart`、`flutter/lib/mobile/widgets/gesture_help.dart`、`flutter/lib/mobile/widgets/floating_mouse_widgets.dart` | 保存本机滚轮开关，从鼠标设置控制实际悬浮组件；按住滚轮中键时关闭组件会释放按键并取消触点。 |
| `flutter/lib/desktop/pages/desktop_setting_page.dart`、`flutter/lib/desktop/widgets/personal_virtual_display_driver.dart` | 在 Windows 个人版常规设置里查询、补装驱动和显示结果。 |
| `src/flutter_ffi.rs`、`src/core_main.rs`、`src/platform/windows.rs`、`src/platform/windows/personal_virtual_display_driver.rs`、`src/platform/win_device.rs` | 对接本机设置、固定的管理员安装命令、即插即用状态和设备句柄。 |
| `src/server/connection.rs`、`src/server/connection/personal.rs`、`src/virtual_display_manager.rs`、`src/virtual_display_manager/personal_display.rs` | 创建和切换会话独占的虚拟屏，读回显示模式，按目标身份释放显示器。 |
| `libs/virtual_display/src/lib.rs`、`res/msi/preprocess.py`、`res/msi/Package/Components/RustDesk.wxs` | Windows 从主程序目录加载控制 DLL。个人版 MSI 预处理会核对 x64 驱动、许可和说明，缺失或错用 x86 文件时停止打包。新个人版 MSI 移除了全局卸载共享 Amyuni 驱动的操作；从旧版升级时，旧 MSI 仍可能执行自己的卸载操作，升级后可从设置补装。 |

Flutter 全套通过 218 项，跳过 2 项。回归覆盖悬浮控件开关、虚拟屏初始模式、主动补装和返回结果。Windows Rust 测试验证虚拟屏占用、移除时的身份检查、可用刷新率提示和既有隐私模式的等待与取消逻辑。另以只读方式查询本机显示拓扑并匹配 1920×1080、280 Hz 物理屏。未在本机安装驱动、创建虚拟屏、进行跨设备串流或使用 Android 真机。[Flutter 测试](../target/personal-screen-repair/flutter-settings-final.log) · [Rust 测试](../target/personal-screen-repair/rust-frozen.log) · [Windows 只读验证](../target/personal-screen-repair/windows-readonly-tests.log)

- [Windows x64 MSI，1.5.3.29925184](../target/personal-control-super-dist/RustDeskPersonal-x64.msi)。MSI 本体未签名。已对包内 Amyuni 驱动目录文件验证 Microsoft Windows Hardware Compatibility Publisher 签名，并确认 INF 和 x64 驱动 DLL 均属于该签名目录。[Windows 成品核验](../target/personal-control-super-build/windows/verification.json)
- [Android arm64 APK，4099](../target/personal-control-super-dist/RustDeskPersonal-arm64-4099.apk)。沿用 4098 的签名证书和原生库，重新编译了悬浮控件及设置界面。[Android 成品核验](../target/personal-control-super-build/android/verification.json) · [两包 SHA-256](../target/personal-control-super-dist/SHA256SUMS.txt)

## 4100 手机连接详情

在个人版 Android 远控会话中，点底栏 **更多（⋮）→ 显示连接详情** 可显示或隐藏统计浮层。勾选表示已显示。仅观看时也可切换，同一台被控电脑沿用上次的选择。

`flutter/lib/mobile/pages/remote_page.dart` 将勾选项放在三点菜单首位。`flutter/lib/common/widgets/toolbar.dart` 让它与显示菜单里的「显示质量监测」及对应快捷键共用已有的每设备设置。

Flutter 全套通过 221 项，跳过 2 项。新增回归用实际弹出菜单和统计浮层验证显示、隐藏、勾选状态及重新读取设置。此次验证在 Flutter VM 中完成，未建立远控会话或使用 Android 真机、模拟器。[测试日志](../target/personal-connection-details-build/flutter-full.log)

[Android arm64 APK，1.5.3（4100）](../target/personal-connection-details-dist/RustDeskPersonal-arm64-4100.apk) 沿用 4099 的签名，已核验包内 AOT 包含本次菜单修改。[SHA-256](../target/personal-connection-details-dist/SHA256SUMS.txt) · [成品核验](../target/personal-connection-details-build/android/verification.json)

## 个人版应用图标

个人版使用深青色圆角底、白色 P 和薄荷绿鼠标指针。在手机桌面、Windows 开始菜单和托盘都可以据此识别个人版。[图标母图](branding/app-icon.svg) · [小尺寸预览](../target/personal-icon-build/small-size-preview.png)

- Android 的 `flutter/android/app/build.gradle` 与 `src/main/AndroidManifest.xml` 为个人版选择 `src/personal/res` 里的启动图标、圆形图标和通知小图标。支持主题图标的启动器可使用单色前景。
- Windows 的 `flutter/windows/CMakeLists.txt`、`runner/CMakeLists.txt` 和 `runner/Runner.rc` 在个人版构建时把图标嵌入 EXE，并为窗口和托盘提供 PNG。`res/msi/preprocess.py` 从个人版构建产物读取 ICO，供安装包和快捷方式使用。

已从成品核对 Windows EXE 的 10 个图标尺寸、MSI 的快捷方式和托盘资源，以及 Android 五档密度的启动、圆形及通知图标。两端另做了普通版构建资源检查。Windows MSI 未签名，Android 沿用 4100 的签名。这次仅离线核验，未实际安装。[Windows 成品核验](../target/personal-icon-build/windows/branding-verification.json) · [Android 成品核验](../target/personal-icon-build/android/verification.json)

[Windows x64 MSI，1.5.3.29925199](../target/personal-icon-dist/RustDeskPersonal-x64.msi) · [Android arm64 APK，1.5.3（4101）](../target/personal-icon-dist/RustDeskPersonal-arm64-4101.apk) · [两包 SHA-256](../target/personal-icon-dist/SHA256SUMS.txt)

## 更换 Windows 个人版高刷虚拟显示驱动

Windows x64 个人版的超级屏和无线副屏改用 VirtualDrivers Virtual Display Driver 25.7.23，驱动版本为 11.30.4.434。更新 Windows 个人版后，打开 **设置 → 常规 → 高刷虚拟显示驱动 → 安装高刷驱动**，按 Windows 提示确认管理员权限和驱动发布者。手机会话可选 **超级屏 → 1920 × 1080 → 360 Hz → 应用**。如 Windows 将虚拟屏设为复制，请先在系统显示设置中改为扩展。[驱动发行页](https://github.com/VirtualDrivers/Virtual-Display-Driver/releases/tag/25.7.23)

首次安装使用的配置中有 82 个「分辨率＋刷新率」组合。下表是配置中的请求上限。Windows 实际应用的模式、手机解码输出和串流帧率需要分别核对。

| 分辨率 | 配置中的最高刷新率 |
| --- | ---: |
| 1280×720、1600×900、1920×1080、2560×1440、3440×1440、3840×2160、5120×1440 | 480 Hz |
| 5120×2880 | 280 Hz |
| 7680×4320 | 120 Hz |

已有 VirtualDrivers 配置的电脑会沿用自己的模式表，Windows 枚举的可用档位可能不同。新装配置提供一个常驻的扩展屏，个人版使用时独占该屏，退出时恢复会话前的显示模式。高刷配置会保存在独立目录，卸载个人版后其他应用仍可使用已安装的驱动。旧版 MSI 升级时，Windows Installer 会按旧包自身的规则执行卸载步骤。

本次改变的运行路径如下。

| 文件 | 实际行为 |
| --- | --- |
| `src/virtual_display_manager/personal_display.rs` | 按 PnP 硬件 ID 和 Windows 显示路径锁定目标，检查独占、预检模式、核对当前桌面与实际输出信号，释放时还原原模式。 |
| `src/virtual_display_manager.rs`、`src/server/connection.rs`、`src/server/display_service.rs` | 个人版无头连接使用 Windows 已启用的常驻屏。手机端旧的通用插拔入口随旧驱动退役，普通分辨率操作尊重会话独占。 |
| `src/privacy_mode.rs`、`src/privacy_mode/win_virtual_display.rs` | 个人版虚拟屏隐私模式认领同一个经过验证的高刷屏，退出时恢复显示。 |
| `src/platform/windows/personal_virtual_display_driver.rs`、`src/platform/windows.rs`、`src/core_main.rs` | 在本机设置中显式安装并查询驱动，保留已有第三方配置。个人版停止调用旧驱动安装与卸载命令。 |
| `flutter/lib/desktop/pages/desktop_setting_page.dart`、`flutter/lib/desktop/widgets/personal_virtual_display_driver.dart`、`flutter/lib/common/widgets/personal_display_settings.dart` | 设置提供高刷驱动补装入口。超级屏与无线副屏直接显示被控端返回的失败原因。 |
| `res/msi/preprocess.py`、`res/msi/Package/Components/RustDesk.wxs`、`res/msi/Package/Fragments/CustomActions.wxs` | 个人版封装经摘要核对的高刷驱动及许可，排除旧驱动包和卸载动作。 |

离线测试覆盖虚拟屏身份、拒绝克隆及多台虚拟屏、旋转后的尺寸，还包括桌面报告 360 Hz 而实际信号只有 60 Hz 时的拒绝路径。Windows Rust 相关测试通过 5 项，Flutter 全套通过 222 项、跳过 2 项。本机未安装新驱动、未更改系统信任、未连接手机。[Rust 显示测试](../target/personal-amyuni-build/personal-vdd-tests-final.log) · [隐私模式测试](../target/personal-amyuni-build/personal-privacy-tests-final.log) · [Flutter 测试](../target/personal-amyuni-build/flutter-final.log)

Windows MSI 共核对 97 个文件。第三方 UMDF 驱动的 CAT 由 SignPath Foundation 签名，INF 与 DLL 均通过 Authenticode 目录成员验证。SetupAPI 在本机返回 0xE0000242（发布者尚未预先信任），SignTool 的内核签名策略验证未通过，MSI 本身未签名。实际安装、Windows 枚举 360 Hz 及跨设备视频输出尚待设备验收。[微软 SetupAPI 文档](https://learn.microsoft.com/en-us/windows-hardware/drivers/install/using-setupapi-to-verify-driver-authenticode-signatures) · [Windows 成品核验](../target/personal-amyuni-build/windows/verification.json)

[Windows x64 MSI，1.5.3.29925269](../target/personal-amyuni-dist/RustDeskPersonal-x64.msi) · [Android arm64 APK，1.5.3（4102）](../target/personal-amyuni-dist/RustDeskPersonal-arm64-4102.apk) · [两包 SHA-256](../target/personal-amyuni-dist/SHA256SUMS.txt)

## 实体显示器断电时连接

被控电脑保持开机、联网并运行个人版服务。在 Windows 的 **设置 → 常规 → 高刷虚拟显示驱动** 安装一次驱动。此后，实体显示器断电或拔掉显示线，手机可以直接发起普通远控或仅观看连接，无需预先开启超级屏。

上一版只能使用 Windows 已经启用的显示输出。新版在普通视频会话通过授权后检查本机控制台的显示路径。如果已有活动屏幕，就使用原有画面。如果所有输出都已失去连接，就预检并临时启用已安装的 MttVDD 虚拟屏，等采集端按设备名找到它后再向手机返回屏幕列表。缺少驱动或启用失败时，手机会收到相应原因。电脑睡眠或关机时，需要先唤醒或开机。

虚拟屏激活只发生在本机控制台。使用虚拟屏时，连接过程不模拟鼠标移动来唤醒实体屏。部分显示器关屏后仍向 Windows 报告活动，程序会继续沿用原来的屏幕。虚拟屏断线后保持可用，程序不将这次临时启用写入 Windows 的持久显示配置。

| 文件 | 本次改变的路径 |
| --- | --- |
| `src/server/connection.rs` | 普通远控登录在授权后准备显示器，将返回的实际屏幕索引交给首个视频订阅。 |
| `src/server/display_service.rs` | 在阻塞工作线程完成枚举，等待目标虚拟屏出现在 Windows 采集列表，超时返回错误。 |
| `src/virtual_display_manager/personal_display.rs` | 识别现有活动路径；无活动输出时只选择硬件 ID 为 MttVDD 的可用虚拟目标，预检、复核拓扑、临时启用并读回。 |

Windows Rust 定向测试通过 5 项，其中两项新增回归分别核对无屏候选目标和抓屏枚举中的目标索引。本机只读查询发现活动显示路径，未枚举到 MttVDD。未关闭实体屏、修改系统显示配置或建立真实远控会话；断电后的真实首帧仍待设备验收。[定向测试日志](../target/personal-headless-build/rust-headless-tests.log)

[Windows x64 MSI，1.5.3.29925283](../target/personal-headless-dist/RustDeskPersonal-x64.msi) 延用上一版驱动、82 个模式和应用图标。MSI 未签名，已从成品核对更新后的 Rust DLL 和驱动文件。手机可以继续使用 4102。[SHA-256](../target/personal-headless-dist/SHA256SUMS.txt) · [成品核验](../target/personal-headless-build/windows/verification.json) · [普通版编译检查](../target/personal-headless-build/official-check.log)
