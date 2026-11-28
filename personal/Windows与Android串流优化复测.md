# 个人版高刷、拥塞直连与 Android 解码复测

本轮以当前个人版工作区作基线，保留两项产品改动。Windows 被控端在低带宽直连时将视频写入与反向输入读取分开；Android 主控端按解码器的实时性能资料选择硬件，在缺少资料时利用输出帧数和积压调整自动帧率。测试使用 RTX 4060 Laptop GPU、合成画面、已录制的真实 HEVC 码流、Windows JVM 和本机网络回环。

## 借鉴的实现

Parsec 的 BUD 把网络拥塞与编码器控制联系起来，设计中优先照顾交互延迟。我们分别记录正向视频的到达时间和反向输入的读取延迟，检查改善发生在哪个方向。[Parsec BUD](https://parsec.app/blog/a-networking-protocol-built-for-the-lowest-latency-interactive-game-streaming-1fd5a03a6007)

Moonlight Android 优先查厂商性能点和可达帧率。Android 文档把码流规格上限与设备吞吐分开，所以个人版保留规格值作合法范围，改用当前编码尺寸下的性能数据为硬解器排序。Sunshine 的 NVENC 单帧 VBV 能约束码率尖峰。个人版此前用相同素材缩小 VBV 时测到首帧文字亮度误差上升，因此本轮保留原编码参数，使用相同压缩字节对照网络与解码改动。[Moonlight Android](https://github.com/moonlight-stream/moonlight-android/blob/master/app/src/main/java/com/limelight/binding/video/MediaCodecDecoderRenderer.java) · [Android 能力接口](https://developer.android.com/reference/android/media/MediaCodecInfo.VideoCapabilities) · [Sunshine NVENC 配置](https://docs.lizardbyte.dev/projects/sunshine/v2025.922.195653/md_docs_2configuration.html) · [此前 VBV 与画质对照](720p480逐帧与低带宽复测.md)

## Windows 高刷离屏对照

| 场景 | 当前同步编码 | 两帧在途探针 | 单帧期限 |
|---|---:|---:|---:|
| 720p／480 FPS，按时就绪比例 | 39.44%–40.23% | 49.47%–51.28% | 2.083 ms |
| 1080p／280 FPS，按时就绪比例 | 96.11%–96.31% | 97.50%–97.82% | 3.571 ms |

按时就绪从离屏画面的计划时刻量到完整视频消息序列化完成。720p 各组平均约 479.5 FPS，双帧在途将按计划时刻计算的 P99 从 2.884–3.171 ms 降至 2.839–2.879 ms。若从真正开始处理该帧算起，P99 从 2.365–2.379 ms 升到 2.470–2.477 ms，最慢完整秒也未提高。1080p 同步组最慢完整秒为 276 和 278 帧，双帧组为 278 和 279 帧。固定顺序的 960 个源帧在各组得到逐字节相同的 HEVC 码流和相同的解码哈希。

另一次对照把同样的 BGRA→NV12 转换移到计时前，720p 按时比例从 65.94%–68.76% 提到 85.57%–86.07%。这组输入已驻留显存，两种输入的差异提示实时颜色转换值得继续优化。正式串流仍要实时转换新画面。项目里的 WGC 已直接传递原纹理；复用转换视图在 720p 未得到可重复的按时率改善。双帧探针只通过正常结束时排空的验证，切屏、重新建编码器和设备丢失涉及待处理纹理的归属，本轮继续交付同步 NVENC。

## Windows 拥塞直连

在已认证的 Windows 个人版 WebRTC 直连中，有效限额不超过 8 Mbps 时，视频消息交给已有发送任务。该任务一次只处理一条消息，写入阻塞时主循环可以继续读手机输入。限额更高或未设限额时，沿用原有的大关键帧分流。原有同向有序发送、编码器与协议格式继续使用。

| 源视频及单向链路 | 反向输入 P99，基线 → 候选 | 视频结果 |
|---|---|---|
| 8 Mbps 桌面素材，经 2 Mbps 限速代理 | 1,851／2,229 ms → 0.655／0.713 ms | 每轮 1,388 帧、3,302,004 字节全部按序一致。视频到达 P95 约 10.6–10.8 秒 |
| 1 Mbps 游戏素材，经 450 kbps 限速代理 | 0.803／0.862 ms → 0.765／0.845 ms | 视频到达 P95 约 16.5 秒，此组主机写入很快完成 |
| 8 Mbps 桌面素材，经 8 Mbps 限速代理 | 未见可重复的改善 | 稳定区间最慢秒基线 355／356 帧，候选 356／354 帧。发送完成通知 P95 从 34／36 µs 增至 137／146 µs |

以上使用同进程两端建立真实 WebRTC 数据通道，通过本机 UDP 代理按原录像时标重放，反向时延量到主机解析合成鼠标消息。2 Mbps 组故意持续超载，未运行真实会话的编码码率与供帧反馈；视频仍持续排队。收益在反向操作响应，未测出节省视频字节或提高送达帧率。

补充一组更接近正式供帧的测试：上一帧被连接取走后才允许下一帧开始。相同的 2 Mbps 代理下，基线反向输入 P99 为 1,234／1,380 ms，候选为 0.725／0.762 ms，正向送达 P95 在两组都约 5.42 秒。每轮 1,107 条反向输入和全部 1,388 个视频消息都按序收到。此结果同样只量到主机读取，没有模拟实际编码器、自动码率或手机呈现。

## Android 主控端

H.264／HEVC 硬解选型按实际编码宽高查询。API 29 起优先看厂商保证的性能点；系统没有发布性能点时参考可达帧率。候选都缺数据时保留厂商排序。分辨率或解码器改变后更新反馈，避免把原尺寸的估值带入新画面。手动直连仍按用户选择的帧率发送上限。

未知性能的手机在队列积压且有输出样本时才会按实际输出来降帧。持续正常输出后逐步恢复；静止画面的低 FPS 不用于推断解码速度。例子中自动模式有 20 FPS 输出并积压时从 30 调至 18 FPS，恢复供帧后升至 21 FPS。480 FPS 中继请求下，若实际输出 300 FPS 且队列积压 61 帧，则先降至 240 FPS。这里的数字来自离线逻辑用例。

SDK 36 Kotlin 专项编译通过。JVM 验证 13 组，旧基线在新增的选型用例里误选仅有 960 FPS 码流规格上限的解码器，新版选中了目标尺寸有 120 FPS 性能数据的硬解器。4 种回调场景共 24 轮 HEVC 重放，每轮 19,128 个压缩包，已核对包数、字节数与呈现回调计数。真机硬解吞吐、面板输出、游戏操作到成像时延和热稳定性尚未实测。

## 正式代码的改动范围

- Windows 的 [connection.rs](../src/server/connection.rs) 保存和更新本连接的低带宽状态；[personal_video_send.rs](../src/server/connection/personal_video_send.rs) 选择需独立发送的视频。
- Android 的 [PersonalVideo.kt](../flutter/android/app/src/main/kotlin/com/carriez/flutter_hbb/PersonalVideo.kt) 选择硬解器并更新编码尺寸对应的性能提示；[android_surface.rs](../src/client/android_surface.rs) 将可用估计或未知状态传递给帧率控制，并在解码器重建时清除旧值。
- 共享客户端 [io_loop.rs](../src/client/io_loop.rs) 在同一把锁里读取并清零每秒帧数，消除采样间隙漏记回调的机会。个人版 Android 硬解路径在缺少性能数据时使用积压和实际出帧进行反馈。

## 安装包与校验

Windows Release 配置通过 39 项 Rust 定向回归，含客户端反馈 6 项、网络发送判定 1 项、QoS 29 项和发送预算 3 项。

Android arm64 APK 的 versionCode 为 4103，版本名为 1.5.3。已核对只含 arm64-v8a、包内 Rust 库来自本轮交叉构建、DEX 已更新、签名证书与 4102 一致。ZIP、Rust 和 Flutter AOT 的 16 KiB 对齐通过检查。

Windows x64 MSI 版本为 1.5.3.29925320。已解包核对 97 个载荷文件、Rust DLL、Flutter AOT 和升级标识。MSI 本体未签名。随包虚拟屏驱动与上一版逐文件相同；目录签名及成员核验通过，本机内核策略校验未通过，本轮没有安装驱动。

以下路径相对于当时的构建机工作区。原始记录与安装包保存在本机的 `target/` 下，仓库不随附这些文件。

| 复测记录 | 本机目录 | 文件 |
| --- | --- | --- |
| Windows 编码时标和码流校验 | `target/personal-parsec-host/` | `Windows-NVENC离屏复测.md` |
| 拥塞直连与逐帧供给 | `target/personal-network-now/` | `screen-2000-abba.jsonl`、`game-450-abba.jsonl`、`screen-8000-independent.jsonl`、`screen-2000-supply-abba.jsonl`、`低带宽直连网络回放.md` |
| Android 解码生命周期和回放 | `target/personal-parsec-android/` | `probe-lifecycle.log`、`replay.csv` |
| Windows Rust 测试 | `target/personal-stream-perf-build/` | `rust-tests-client-io_loop-tests.log`、`rust-tests-network-send.log`、`rust-tests-server-video_qos.log`、`rust-tests-server-video_service-personal_budget.log` |
| 安装包内容校验 | `target/personal-stream-perf-build/` | `android/verification.json`、`windows/verification.json` |

本轮安装包和 `SHA256SUMS.txt` 位于构建机的 `target/personal-stream-perf-dist/`。下表摘要对应这两个历史文件。

| 文件 | SHA-256 |
| --- | --- |
| `RustDeskPersonal-x64.msi` | `85ab557936fb0dda76a3199f283541fba2f918026dee3d0267f38adb32ea5a9b` |
| `RustDeskPersonal-arm64-4103.apk` | `c2d575e73d703e763f2a07bfe00d9b0890fff397c53b08c72ad25d7a8b487377` |
