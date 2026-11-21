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

## 配对和维护

- 客户端使用 `personal` Cargo feature。Windows 在「设置 → 网络 → ID/中继服务器」填写地址、服务器 CA、设备名称和配对码，Android 通过「设置 → ID/中继服务器」打开同一个表单。首次配对使用路由器初始化命令生成的管理员代码。连接页保留远程 ID 输入，个人设备列表显示在常用设备区域。控制端保存的远控密码留在本机。
- 管理员在同一个「ID/中继服务器」窗口里设置 12–64 个字符的固定配对码和新设备权限。固定码可重复使用，重启后继续有效，由管理员手动更改或停用。临时配对码一次有效，10 分钟过期。服务端对固定码限频并保存带盐校验值。
- 若由 C8 发送唤醒包，把 `lan_broadcast` 设为目标 LAN 的 IPv4 定向广播地址，例如 `192.168.66.255:9`。设备卡里登记目标 MAC。其他地点可指定同一局域网内已配对、在线的 Windows 设备为发送端。
- 在停服时备份 `server.json`、`devices.json` 和服务端 TLS 证书及私钥。恢复后核对文件所有者和权限。管理员设备丢失时，停服后用 `rustdesk-personal-server recover /etc/rustdesk-personal` 签发新配对码，恢复服务后先配对新管理员，再撤销丢失的设备。
- 部署后用移动数据网络验证 IPv6 入站、自动中继及换址重连。先用默认中继限额短测数分钟，比较空闲和满载时的 CPU、RSS、WAN 吞吐、DNS 和 Wi-Fi 延迟。根据上网延迟和 WAN 带宽余量调整中继限额。

## 客户端构建和验收

仓库的「RustDesk 个人版」工作流可构建 Windows x64 MSI、Android arm64 APK 和路由器服务端。使用发布用 Android 签名时配置仓库的 `ANDROID_SIGNING_KEY`、`ANDROID_ALIAS`、`ANDROID_KEY_STORE_PASSWORD` 和 `ANDROID_KEY_PASSWORD`。欠缺这些密钥时工作流上传用于安装测试的调试签名 APK。

普通虚拟屏保留上游容量。无线副屏通过有明确索引的 RustDesk IDD 分配和释放单独的屏幕，Windows 被控端需要系统信任的 RustDesk IDD 驱动。官方 v0.4 发布包使用测试签名。 [RustDesk IDD 发布](https://github.com/rustdesk-org/RustDeskIddDriver/releases/tag/v0.4)

画质页的数值用于设定编码上限，实际帧率和码率以会话监视器为准。高画质、无线副屏、现场静音和 Android 被控授权需要两端实机验证。静音随正常会话结束恢复。强制终止整个 Windows 被控进程时，可能需要手动恢复扬声器音量状态。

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
