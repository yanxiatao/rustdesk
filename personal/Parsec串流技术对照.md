# Parsec 高画质、高帧率串流与个人版对照

对照范围是 Windows 被控端到 Android 主控端。Parsec 官网标注最高 240 FPS，4K 档最高 60 FPS。其早期 240 FPS 演示使用 H.264、千兆有线局域网、100 Mbps 码率上限和两台 240 Hz 显示器。用 1000 FPS 相机同时拍摄两块屏幕，对同一画面变化测得约 4–8 ms 的显示差。这一测法涵盖抓屏到客户端呈现，未计入手机操作传回游戏的时间。[产品规格](https://parsec.app/) · [240 FPS 实验方法](https://parsec.app/blog/parsec-game-streaming-total-latency-at-240-frames-per-second-c0818cc0daa5)

## Parsec 如何取舍

| 环节 | 公开实现和取舍 |
| --- | --- |
| 抓屏到编码 | Windows 早期技术说明采用 Desktop Duplication 取得显存纹理，用 GPU 着色器完成 RGB/YUV 转换，避免把整幅原始图像读回系统内存。显卡做硬件编码，客户端尽可能硬解并直接渲染。这里的零拷贝指避免 CPU 往返；仍然有颜色转换、表面同步和等待编码完成的成本。当前所有平台具体使用的抓屏 API 和编码参数没有完整公开。[工程说明](https://parsec.app/blog/description-of-parsec-technology-b2738dcc3842) · [现行技术介绍](https://parsec.app/technology) |
| 帧率与画质 | 游戏文档建议 1080p、60 FPS 以上、25 Mbps 以上，开启 HEVC，关闭强制恒定帧率与 4:4:4。程序员和文字工作则可以启用两者。4:4:4 保留细小彩色文字边缘的色度信息，最高画质档还可以启用多遍编码。Android 的官方功能表列有 H.264、HEVC 解码，4:4:4 解码仅列于桌面端。[游戏设置](https://support.parsec.app/hc/en-us/articles/32361373629972-Gaming-Playtesting-Build-Reviews-and-QA) · [文字设置](https://support.parsec.app/hc/en-us/articles/32361397075604-Programmers-and-Writers) · [平台功能](https://support.parsec.app/hc/en-us/articles/32381463419924-Feature-Matrix) · [画质档位](https://support.parsec.app/hc/en-us/articles/32381443626516-All-Advanced-Configuration-Options) |
| 传输与播放 | BUD 基于 UDP，把重传、拥塞反馈与编码码率联系起来。团队公开的优先顺序是延迟、帧率、画质。默认静止画面可以停发，持续运动时观察实际发送帧率。诊断信息能同时看抓屏加编码耗时、实际与目标码率，以及快慢重传和拥塞事件。其当前精确拥塞阈值、丢弃规则和编码器内部流水线未公开。[BUD 工程说明](https://parsec.app/blog/a-networking-protocol-built-for-the-lowest-latency-interactive-game-streaming-1fd5a03a6007) · [官方统计口径](https://support.parsec.app/hc/en-us/articles/32381603663636-Stream-Overlay-Stats-and-Logging) |

## 个人版最值得验证的三处

1. **局域网高刷先看超期帧。** 个人版已具备 WGC 显存纹理到 HEVC NVENC 的路径。此前一个 15 秒、1080p 的实体屏样本中，经本机 WebRTC 回环核对到 4200 帧，即 280.00 FPS，同机传统 DXGI 串行对照为 78.33 FPS。测试使用小窗口动画、全屏采集，收端核对到编码消息。720p／480 的单帧预算只有 2.083 ms，另一次离屏 P4 短测中，NVENC 等位流可读的 P99 为 2.56–2.79 ms。这个调用也在等待前序 GPU 工作。下一次对比可保持码率、画质与素材相同，先用预转换并驻留显存的 NV12 对照实时 BGRA→NV12，分离颜色转换的影响，再比较当前单帧同步路径与最多两帧在途的路径，同时记录按时可发比例、最慢秒和帧在队列中停留的 P99。多一帧在途若只是把旧画面晚送出去，对交互没有收益。[实体屏实验](实体屏抓屏与省流对照.md) · [逐帧分类](720p480逐帧与低带宽复测.md)
2. **低带宽要同时算画面新鲜度和清晰度。** 本项目的 1 Mbps 游戏样本中，一个约 31 KB 的预测帧就需要约 250 ms 才能发完。实测编码并用限速模型重放后，缩小编码器的 VBV 缓冲把最慢秒从 23 帧提高到 51 帧，但首帧文字亮度误差从 7.15 升至 16.58。更值得测试的是让现有码率控制更早看到发送排队，例如按最老待发视频帧已等待的时间提前调整后续编码。用同一段录像比较运动后 500 ms 的逐帧画质、首屏文字和限时送达率。项目当前 WebRTC 数据通道使用可靠、有序交付，分片重组也依赖这一语义。直接把通道设为无序会破坏重组。[HEVC 对照](720p480逐帧与低带宽复测.md) · [WebRTC 实现](../libs/hbb_common/src/webrtc.rs) · [现有码率控制](../src/server/video_qos.rs)
3. **手机端单独量发送、解码和呈现。** 个人版 Android 已有 H.264／HEVC 的 MediaCodec 到 Surface 路径，能在支持的设备上请求低延迟解码。连接详情应对照请求 FPS、实际接收 FPS、输出回调 FPS 和积压情况一起读。Android 的呈现回调允许延迟或成批到达；它能定位解码链路，不能单独证明面板刷新率或操作到画面的总延迟。游戏档可先用 HEVC 4:2:0 量这些指标，办公档用彩色细字滚动后停住的素材，另量文字边缘和停住后发送的字节。[项目解码复测](720p480逐帧与低带宽复测.md) · [Android 呈现回调](https://developer.android.com/reference/android/media/MediaCodec.OnFrameRenderedListener)

做上面的对照时，有三个现有实现会影响结果。

- Windows 自动高刷抓屏有生效条件。在支持的 NVIDIA HEVC 显存编码路径，全体观看者手选至少 90 FPS、关闭省流，且会话带宽预算超过 8 Mbps 或无限额时，才会尝试 WGC。比较局域网与 1 Mbps 两组数据时要记录实际抓屏后端，否则还会把抓屏路径变化算进网络差异。WGC 自身的三个纹理槽用于取最新帧；编码器当前仍同步等待位流。[视频服务](../src/server/video_service.rs) · [WGC 条件](../src/server/video_qos.rs) · [抓屏帧池](../libs/scrap/src/dxgi/wgc.rs)
- 个人版已经按网络反馈调码率。WebRTC 大关键帧另设发送任务，能缓解反向输入受阻，但同向视频仍需按序发送和重组。可在局域网回环上注入短暂突发丢包，记录编码完成、本机出队、接收完成三处时刻，分别观察同向视频停顿与反向输入延迟，并与 C8 TCP 中继单独比较。跨机比较单向绝对时延时需另行校准时钟。[大关键帧处理](../src/server/connection/personal_video_send.rs) · [路由与中继](../src/personal.rs)
- Android 已在设备声明支持时启用 MediaCodec 低延迟选项，并约束输入队列。当前自适应帧率还会参考 MediaCodec 的 getSupportedFrameRatesFor 上界。Android 将该值定义为码流标准允许的范围，厂商性能点和实际输出帧间隔更适合估计设备吞吐。[Android 解码能力文档](https://developer.android.com/reference/android/media/MediaCodecInfo.VideoCapabilities) 用已有的压缩包和 PTS 离线回放可以量出排队与应用侧分配；屏幕实际显示了多少个独立画面，需要另行测量。Parsec 也把其 Android 客户端列为实验性平台。[Android 解码实现](../flutter/android/app/src/main/kotlin/com/carriez/flutter_hbb/PersonalVideo.kt) · [Parsec Android 说明](https://support.parsec.app/hc/en-us/articles/32381582866452-Install-Parsec-App-on-Android)

本文依据 Parsec 官方资料、个人版当前源码及已有测试记录。本轮没有安装或运行 Parsec，没有新增帧率数据，也没有修改软件。
