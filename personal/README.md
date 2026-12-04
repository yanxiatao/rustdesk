# RustDesk 个人服务端

服务端独立编译，通过 TLS 1.3 管理设备和协调 P2P，用一次性中继票据验证两端，再转发客户端的会话密文。默认中继只接纳一组设备对，同组连接共享 8 Mb/s。TLS 信任根、配对凭据和每台被控机的 RustDesk 密码各有独立用途。

## 编译和安装

1. 在路由器上用 `ubus call system board`、`uname -m`、`free` 和 `df -h /overlay` 核对型号、架构、可用内存和闪存。交叉编译目标按实机确认。
2. 服务端在项目根目录执行 `cargo test --manifest-path personal/Cargo.toml --locked --workspace`。64 位 ARM 固件使用 `cargo zigbuild --manifest-path personal/Cargo.toml --locked --release --target aarch64-unknown-linux-musl -p rustdesk-personal-server`，从 `personal/target/aarch64-unknown-linux-musl/release/` 取程序。
3. 在工作站生成专用私有 CA 和服务端证书。服务端证书的 SAN 应包含客户端输入的 DDNS 域名，使用 IP 连接时需要相应的 IP SAN。CA 私钥留在工作站。将签发的服务端证书和私钥分别保存为路由器上的 `/etc/rustdesk-personal/tls.crt` 与 `tls.key`。用 `openssl x509 -in ca.crt -outform DER | openssl base64 -A` 导出客户端配对所需的 CA 文本。
4. 在路由器创建专用的 `rustdesk` 用户及组，把二进制放到 `/usr/bin/rustdesk-personal-server`，安装 `openwrt/rustdesk-personal` 为 `/etc/init.d/rustdesk-personal`，将示例 `server.json` 复制到状态目录。安装后二进制和启动脚本由 root 持有，状态目录及其中文件由服务账户持有，目录权限设为 `0700`，私钥和设备状态文件权限设为 `0600`。
5. 首次启动前运行 `rustdesk-personal-server init /etc/rustdesk-personal` 生成管理员的一次性配对码。若用 root 初始化，启动前将新创建的 `state.lock` 和 `devices.json` 交给服务账户。使用 `/etc/init.d/rustdesk-personal start` 启动，随后用 `logread` 核对监听信息。
6. 示例只监听 IPv6 回环。外网部署在 `server.json` 中将 `listen` 改为 `["::"]`，确认 DDNS 的 AAAA 指向 C8。MWRT 的 WAN 输入规则只允许 IPv6 TCP/UDP 21116 和 TCP 21117，并保留本机管理入口的现有范围。客户端可达性确认后，再用 `/etc/init.d/rustdesk-personal enable` 设置开机启动。

`listen` 可以分别添加 IPv4 和 IPv6 地址。IPv4 专用外网无法连接只有公网 IPv6 的 C8。调整端口时同时修改防火墙和配对配置。

升级已有部署时，先备份当前二进制与 `/etc/rustdesk-personal`。停服后只替换 `/usr/bin/rustdesk-personal-server`，保持 `root` 所有和 `0755` 权限。用原有配置启动并查看 `logread`。需要回退时停服换回备份的二进制再启动。包内 `openwrt/server.json` 是首次部署的示例。

## 配对和维护

- 客户端使用 `personal` Cargo feature。Windows 在「设置 → 网络 → ID/中继服务器」填写地址、服务器 CA、设备名称和配对码，Android 通过「设置 → ID/中继服务器」打开同一个表单。首次配对使用路由器初始化命令生成的管理员代码。连接页保留远程 ID 输入，个人设备列表显示在常用设备区域。控制端保存的远控密码留在本机。
- 使用新版客户端添加设备前，先升级个人服务端。配对时断线或本机保存凭据失败，可以在同一设备上用原服务器地址、控制端口、CA 和配对码重试。服务端若已完成登记，会返回原凭据，即使一次性码已经用过。已配对设备可继续连接。
- 在「我的设备」的设备菜单里收藏常用设备。收藏后设备会置顶，搜索栏旁的星形按钮可只显示收藏设备。收藏按客户端保存。
- 设备卡显示已填的标签和备注。管理员在原有「编辑」表单中直接勾选主控、被控和管理员权限。
- Android 远控中的「更多 → 切换设备」用同一个设备列表筛选可连接的在线设备。选中后先结束旧会话，再用新设备的正常认证流程连接。
- 管理员在同一个「ID/中继服务器」窗口里设置 12–64 个字符的固定配对码和新设备权限。固定码可重复使用，重启后继续有效，由管理员手动更改或停用。临时配对码一次有效，10 分钟过期。服务端对固定码限频并保存带盐校验值。
- 在同一个窗口点「取消配对」，服务端撤销本机登记并结束相关会话，客户端随后清除本机凭据。无法联系原服务器时，可取消并保留凭据以便重试，也可单独确认「仅清除本机配对」后配对新服务器。原服务器可能仍保留登记，需要管理员另行撤销。在线撤销最后一台管理员设备前，需要先配对另一台管理员设备。
- Windows 安装版在「设置 → 常规 → 服务」开启或关闭「开机自动启动被控服务」。Windows 会请求管理员确认。开启将服务设为自动，关闭将服务设为手动。上方「启动／停止」仍用于控制当前服务。Android 在「设置 → 增强功能 → 开机自启动」开启或关闭。开启后，手机重启首次解锁时启动被控服务。需要共享画面时，点服务通知或到「共享屏幕 → 屏幕录制」完成系统授权。C8 用 `/etc/init.d/rustdesk-personal enable` 或 `disable` 管理自启动。
- 管理员在设备卡原有菜单点「设置唤醒」，可查看和修改已保存的目标 MAC 与发送端，也可点「清除唤醒设置」。若由 C8 发送唤醒包，把 `lan_broadcast` 设为目标 LAN 的 IPv4 定向广播地址，例如 `192.168.66.255:9`。其他地点可在发送设备列表中选择同一局域网内已配对且有被控权限的 Windows 设备。列表标记在线状态，发送时要求该设备在线。使用唤醒设置回显需升级 C8 服务端，可继续使用已有的服务配置和设备登记数据。
- 已配置唤醒的离线设备可以点卡片唤醒并连接。客户端最多等待 90 秒，可随时取消等待。卡片菜单里的「唤醒」只发唤醒包。
- 在停服时备份 `server.json`、`devices.json` 和服务端 TLS 证书及私钥。恢复后核对文件所有者和权限。管理员设备丢失时，停服后用 `rustdesk-personal-server recover /etc/rustdesk-personal` 签发新配对码，恢复服务后先配对新管理员，再撤销丢失的设备。若已登记 32 台设备，使用 `rustdesk-personal-server recover /etc/rustdesk-personal --replace <丢失的设备ID>`。新管理员成功配对时，服务端同时撤销指定设备的原凭据和会话。恢复码到期或配对失败时保留原登记。
- 部署后用移动数据网络验证 IPv6 入站、自动中继及换址重连。先用默认中继限额短测数分钟，比较空闲和满载时的 CPU、RSS、WAN 吞吐、DNS 和 Wi-Fi 延迟。根据上网延迟和 WAN 带宽余量调整中继限额。

## 客户端构建和验收

Windows x64 与 Android arm64 的 480 FPS、8K 虚拟屏、省流、会话横屏和 VB-CABLE 麦克风使用方法及离屏测量结果见[高刷串流与手机功能验收](高刷串流与手机功能验收.md)。

本机 NVENC 上限、720p／480 和 1080p／280 的逐帧时限、低带宽对照、局域网直连及 Android 解码改动见[高刷与安卓解码性能复测](高刷与安卓解码性能复测.md)。

280 Hz 实体屏上四条抓屏路径的收端帧率、WGC 开关、NVENC 同步编码耗时及 H.264 无损省流数据见[实体屏抓屏与省流对照](实体屏抓屏与省流对照.md)。

720p 请求 480 FPS 时的逐帧超期归因、低带宽 HEVC 游戏切场对照和 Android 呈现回调优化见[720p 480 FPS 逐帧与低带宽复测](720p480逐帧与低带宽复测.md)。

仓库的「RustDesk 个人版」工作流可构建 Windows x64 MSI、Android arm64 APK 和路由器服务端。使用发布用 Android 签名时配置仓库的 `ANDROID_SIGNING_KEY`、`ANDROID_ALIAS`、`ANDROID_KEY_STORE_PASSWORD` 和 `ANDROID_KEY_PASSWORD`。欠缺这些密钥时工作流上传用于安装测试的调试签名 APK。

个人版 Android 的本地包和 CI 包按 UTC 构建时间自动生成 `versionCode`，本地打包无需手填 `--build-number`。用 `flutter build apk --release --target-platform android-arm64 --split-per-abi` 生成 arm64 包。两处使用同一签名证书时，较晚构建的包可以覆盖安装较早的包。

本地打包沿用工作流的编译选项。设置 `RUSTDESK_PERSONAL_BUILD=1` 后，Windows x64 用 `python build.py --portable --flutter --skip-portable-pack --hwcodec --vram`，Android arm64 用 `flutter/ndk_arm64.sh`。两端都需要 VCPKG 提供的 FFmpeg 库才能启用硬件编解码。在远控会话的连接详情中核对实际启用的编码格式和帧率。

Windows x64 个人版安装包在 `mttvdd` 目录附带 VirtualDrivers Virtual Display Driver（MttVDD）。在 Windows 被控端打开「设置 → 常规 → 高刷虚拟显示驱动」，点击「安装高刷驱动」并确认管理员提示。超级屏和无线副屏每次由一个会话独占虚拟屏。有实体屏时，请在 Windows 显示设置中启用虚拟屏并选择「扩展这些显示器」。可用分辨率和刷新率以 Windows 为该虚拟屏列出的模式为准。[高刷虚拟显示驱动验收](UU功能与验收.md#更换-windows-个人版高刷虚拟显示驱动)

画质页的数值用于设定编码上限，实际帧率和码率以会话监视器为准。高画质、无线副屏、现场静音和 Android 被控授权需要两端实机验证。静音随正常会话结束恢复。强制终止整个 Windows 被控进程时，可能需要手动恢复扬声器音量状态。

主控和被控端认证时会声明是否支持增量 ICE 候选。服务端在双方都支持时启用增量交换。旧客户端或旧服务端参与的会话通过完整 SDP 协商直连。

服务端在 30 秒的建连窗口内给每个已认证端点分配 24 次 STUN 探测，同一出口 IP 最多累计 48 次。新版主控可在收到应答前发送候选地址，收到应答后再给直连检查最多 7 秒。直连成功后，桌面流量在两端之间传输。需要中继时，同一服务的所有转发方向共享 `relay_mbps` 配置的带宽预算。

已部署的 OpenWrt 服务升级时，停止 `rustdesk-personal` 服务，替换 `/usr/bin/rustdesk-personal-server` 后再启动服务即可。原有证书、配对记录和带宽设置都在 `/etc/rustdesk-personal/`，升级时保留该目录。

Android 直连时，手动设置的帧率作为发送上限，实际接收帧率可在连接详情中查看。多屏会话在显示菜单中按远端布局显示各屏，点布局图或分辨率按钮即可切换到对应屏幕。

Windows 和 Android 的连接详情显示当前是直连还是中继、屏幕分辨率和实测视频接收码率。实测视频码率按收到的视频消息计算，与编码器目标码率分别显示。

手机控制 Windows 时，从会话底栏的「更多 → 办公快捷键」打开快捷键栏。底栏可连续发送多个组合，点铅笔可编辑这台设备的组合，点关闭图标返回会话工具栏。组合以逗号分隔，留空恢复默认。

在 Android 文件传输页的「本机」列表中，点手机工作区或已授权目录内的文件，即可用系统中的应用打开。下载后可切到「本机」查看文件。

Android 用作 Windows 无线副屏时，在「显示 → 副屏分辨率」里选横屏或竖屏尺寸。这些尺寸只在无线副屏会话的虚拟屏上显示。

超级屏和无线副屏共用预设、自定义尺寸和刷新率。预设包含 5120×1440、5120×2880 和 7680×4320，均可切换横竖屏。自定义单边最多 8192，总像素最多 7680×4320，刷新率为 1–480 Hz。Windows 应用模式后，两端通过新模式的关键帧和实际解码尺寸确认结果。驱动拒绝、解码失败、尺寸不符或超时会尝试恢复此前的显示模式和观看屏幕。连接详情分别显示 Windows 被控屏模式、编码尺寸和解码尺寸。物理屏的刷新率由 Windows 只读查询。

Android 可从「我的设备」中在线 Windows 设备的菜单打开「端口映射」。映射只在手机的 `127.0.0.1` 监听，使用远端设备的 RustDesk 密码和加密复用通道。退出映射页面会关闭监听，规则会保留供下次使用。

统一验收时，使用两台 Windows 和一台 Android 检查双向远控、设备切换、唤醒后连接、文件传输、端口映射、多屏分窗和无线副屏。4K 真彩、144 FPS 和 500 Mb/s 上限应分别设置，在 P2P 实际画面下从连接详情取数。C8 外网 IPv6 中继只跑数分钟，同时比较日常上网、DNS 和 Wi‑Fi 延迟，另行核对 IPv4 测试环境与重启后的配对恢复。

本轮新增画中画、多会话终端、超级屏、游戏输入和 Android 视频纹理路径的入口、依赖及验收边界见 [UU 功能与验收](UU功能与验收.md)。需要手机或管理员权限的实测按要求延后。

## 同步上游

`master` 只做快进镜像，`codex/personal` 保存个人版。每周用 `git fetch upstream` 和 `git log master..upstream/master --oneline` 检查变动。将上游提交合并到个人版后，检查独立服务端测试、两端构建和个人版会话，同时确认上游模式可构建。每次发布记录精确的上游 SHA。

## 回归范围

- `src/client.rs`、`src/client/io_loop.rs`、`src/client/login_method.rs`、`src/rendezvous_mediator.rs`、`src/server.rs` 和 `src/server/connection.rs` 接入配对信令、会话授权和撤销。连接存活期需要同时持有媒体传输与控制通道。端口映射的 `src/port_forward.rs` 和 `src/port_forward_mux.rs` 合并控制连接和媒体生命周期，个人模式只让加密复用通道通过。
- `libs/base/protos/message.proto`、`src/server/video_qos.rs` 和 `src/server/video_service.rs` 接入个人版帧率范围和码率上限。`src/virtual_display_manager.rs` 管理副屏的独立索引，普通创建菜单及驱动容量沿用上游。
- `src/common.rs`、`src/flutter.rs`、`src/flutter_ffi.rs` 和 `src/lib.rs` 接入个人版名称、设备管理和网络入口。Android 的 `MainApplication.kt` 及 `libs/scrap/src/android/ffi.rs` 负责系统密钥库。桌面和移动端首页、移动远控菜单以及会话画质控件添加个人版入口，`flutter/lib/web/bridge.dart` 为共享画质面板提供模式查询。
- `Cargo.toml`、`Cargo.lock`、`build.py`、`flutter/ndk_arm64.sh`、Android 的 `build.gradle` 和 Flutter 构建工作流接入独立构建和安装包标识。
- `build.rs` 在 Windows 主机上按编译目标选择构建步骤，使 Android 交叉构建只编译适用的原生代码。
- `personal/server/src/main.rs`、`stun.rs` 和 `stun/linux.rs` 在 Linux 上保留 STUN 请求的目的地址作为回包源地址，使路由器使用多地址或动态 IPv6 地址时，客户端仍能收到来自目标地址的响应。
- `personal/protocol/src/lib.rs`、服务端的 `hub.rs`、`main.rs`、`store.rs` 和客户端的 `src/personal.rs`、`src/personal/profile.rs` 支持固定码的登记和管理。Windows、Android 的连接页继续接收远程 ID；`mobile/widgets/dialog.dart` 把个人版的本机配对和固定码管理接到「ID/中继服务器」。
- `flutter/lib/mobile/pages/remote_page.dart` 在 Android 的显示菜单接入屏幕总览和无线副屏尺寸，复用上游切屏和改分辨率指令。`flutter/lib/common/widgets/personal_shortcuts.dart` 使用原有的按设备设置和按键接口，将会话中的办公快捷键改成可收起的底栏。
- `flutter/lib/mobile/pages/file_manager_page.dart` 允许点开手机本机文件，`flutter/lib/utils/android_documents.dart` 与 Android 的 `DocumentPicker.kt` 把选定文件交给系统查看器。`AndroidManifest.xml` 配置仅可按 URI 临时授予访问的文件提供器。
- `flutter/lib/common/widgets/personal_devices.dart` 在 Android 设备菜单接入端口映射页。`src/lib.rs` 和 `src/ui_session_interface.rs` 为 Android 个人版启用现有的端口监听和会话生命周期。`src/port_forward.rs` 和 `src/port_forward_mux.rs` 启用手机上的加密复用，RDP 启动流程仍在桌面客户端执行。
- `personal_devices.dart` 复用设备搜索、标签和收藏显示切换候选，并在离线卡片上发起唤醒和等待。`personal_device_fields.dart` 在原编辑表单中校验并保存权限勾选。`remote_page.dart` 等上一个手机会话清理完再调用原有连接入口。
- `personal_devices.dart` 在打开「设置唤醒」时通过 `src/personal.rs` 请求已保存的设置，`personal_wake_settings.dart` 负责选择发送端和清除设置。`personal/protocol/src/lib.rs` 定义读取请求，`personal/server/src/hub.rs` 验证管理员权限并拒绝把目标设备设为自己的发送端。
- `src/client/io_loop.rs`、`src/client/helper.rs` 和 `src/flutter.rs` 统计并转发个人版视频流量。`flutter/lib/models/model.dart` 和 `flutter/lib/common/widgets/overlay.dart` 在原有连接详情中读取码率、线路及分辨率。
- Android 的 `build.gradle` 区分个人包。`BootReceiver.kt`、`common.kt` 和 `MainService.kt` 复用已有开机广播、被控服务和通知，解锁后启动网络服务，等用户授权才录屏。`MainActivity.kt`、`server_model.dart` 和 `server_page.dart` 显示服务和录屏的各自状态，支持只停止当前服务。`settings_page.dart` 继续使用原有自启设置。`src/server/connection.rs` 在已认证的 Android 个人远控等待录屏授权时给出错误提示，使用原有会话登录响应。
- `desktop_setting_page.dart` 在原「服务」卡接入 `personal_service_autostart.dart`。`src/flutter_ffi.rs` 用已有异步入口读取和保存 Windows 自启设置，`src/platform/windows.rs` 接入 `service_autostart.rs`，由 Windows 服务管理器保存启动类型。
