use super::*;
use crate::personal::session::{self, Command, DisplayMode};
use crate::virtual_display_manager::personal_display::ExtensionDisplay;
use hbb_common::anyhow::anyhow;

pub(super) struct PendingDisplay {
    pub(super) deadline: tokio::time::Instant,
    pub(super) request_id: u64,
    pub(super) display: usize,
    requested: DisplayMode,
    previous: Option<DisplayMode>,
    previous_display: Option<String>,
    probe_sent: bool,
}

impl Connection {
    pub(super) fn personal_video_message(&mut self, message: Arc<Message>) -> Arc<Message> {
        let frame = message.video_frame();
        let request_id = frame.personal_display_probe;
        if request_id == 0 {
            return message;
        }
        if let Some(pending) = self.pending_personal_display.as_mut() {
            if pending.request_id == request_id && pending.display == frame.display as usize {
                pending.probe_sent = true;
                return message;
            }
        }
        let mut message = (*message).clone();
        message.mut_video_frame().personal_display_probe = 0;
        Arc::new(message)
    }

    pub(super) async fn handle_personal_session(&mut self, value: &str) {
        let result = match session::parse(value) {
            Ok(Command::Microphone { run, enabled }) => {
                self.handle_personal_microphone(run, enabled).await;
                return;
            }
            Ok(command) => self.apply_personal_session(command).await,
            Err(error) => Err(error),
        };
        if let Err(error) = result {
            hbb_common::throttled_log!(
                std::time::Duration::from_secs(5),
                warn,
                "Personal session request failed: {error}"
            );
            self.send(session::command_error(value, &error)).await;
        }
    }

    pub(super) fn set_personal_cursor_tracking(&self, enabled: bool) {
        if self.personal_grant.is_none()
            || !self.is_authed_remote_conn()
            || self.lr.my_platform != "Android"
        {
            return;
        }
        if let Some(server) = self.server.upgrade() {
            server.write().unwrap().subscribe(
                NAME_PERSONAL_CURSOR_TRACKING,
                self.inner.clone(),
                enabled && self.peer_keyboard_enabled(),
            );
        }
    }

    async fn apply_personal_session(&mut self, command: Command) -> ResultType<()> {
        if self.personal_grant.is_none() || !self.is_remote() || !self.peer_keyboard_enabled() {
            self.personal_gamepads.take();
            bail!("此会话没有输入控制权限");
        }
        match command {
            Command::Gamepad { .. } => {
                if self.personal_gamepads.is_none() {
                    let tx = self.inner.tx.clone().ok_or_else(|| anyhow!("会话已关闭"))?;
                    self.personal_gamepads = Some(crate::personal::gamepad::Gamepads::start(tx)?);
                }
                if let Some(pads) = self.personal_gamepads.as_ref() {
                    if let Err(error) = pads.send(command) {
                        self.personal_gamepads.take();
                        return Err(error);
                    }
                }
            }
            Command::Display {
                enabled,
                width,
                height,
                hz,
                request_id,
            } => {
                if self.pending_personal_display.is_some() {
                    bail!("正在验证上次虚拟屏请求");
                }
                if enabled {
                    let requested = DisplayMode { width, height, hz };
                    let previous_display = display_service::get_sync_displays()
                        .get(self.display_idx)
                        .map(|display| display.name.clone());
                    let mut previous = None;
                    if let Some(display) = self.extension_display.as_ref() {
                        let target = display.target();
                        previous = Some(
                            tokio::task::spawn_blocking(move || {
                                target.update_mode(requested)
                            })
                            .await??,
                        );
                    } else {
                        self.extension_display = Some(
                            tokio::task::spawn_blocking(move || {
                                ExtensionDisplay::create_with_mode(requested)
                            })
                            .await??,
                        );
                    }
                    if let Err(error) = self
                        .sync_personal_display(Some(requested), request_id, None)
                        .await
                    {
                        if let Err(restore) = self
                            .restore_personal_display(
                                previous,
                                request_id,
                                previous_display.as_deref(),
                            )
                            .await
                        {
                            bail!("{error}；恢复原显示模式失败：{restore}");
                        }
                        return Err(error);
                    }
                    if let Some(request_id) = request_id {
                        let display = self.display_idx;
                        self.pending_personal_display = Some(PendingDisplay {
                            deadline: tokio::time::Instant::now()
                                + std::time::Duration::from_secs(10),
                            request_id,
                            display,
                            requested,
                            previous,
                            previous_display,
                            probe_sent: false,
                        });
                        self.set_personal_display_probe(display, &request_id.to_string());
                        self.refresh_video_display(Some(display));
                        return Ok(());
                    }
                } else {
                    self.remove_personal_display().await?;
                    self.sync_personal_display(None, request_id, None).await?;
                }
                self.send_personal_display_mode(request_id).await?;
            }
            Command::DisplayConfirm {
                request_id,
                width,
                height,
            } => {
                let Some(pending) = self.pending_personal_display.as_ref() else {
                    return Ok(());
                };
                if pending.request_id != request_id || !pending.probe_sent {
                    return Ok(());
                }
                if tokio::time::Instant::now() >= pending.deadline {
                    self.timeout_personal_display().await;
                    return Ok(());
                }
                let expected = pending.requested;
                if (expected.width, expected.height) != (width, height) {
                    let message = if width == 0 || height == 0 {
                        "控制端无法解码此显示模式".to_owned()
                    } else {
                        format!(
                            "控制端解码为 {width}×{height}，申请的模式为 {}×{}",
                            expected.width, expected.height
                        )
                    };
                    self.fail_personal_display(&message).await;
                    return Ok(());
                }
                if let Err(error) = self.send_personal_display_mode(Some(request_id)).await {
                    self.fail_personal_display(&error.to_string()).await;
                    return Ok(());
                }
                self.clear_personal_display_probe();
            }
            Command::Microphone { .. } => bail!("虚拟麦克风指令进入了错误的处理路径"),
            Command::CursorTracking { enabled } => {
                if self.lr.my_platform != "Android" {
                    bail!("此主控端不支持拖拽指针追踪");
                }
                self.set_personal_cursor_tracking(enabled);
            }
        }
        self.update_auto_disconnect_timer();
        Ok(())
    }

    fn set_personal_display_probe(&self, display: usize, value: &str) {
        if let Some(server) = self.server.upgrade() {
            server.read().unwrap().set_video_service_opt(
                Some((self.video_source(), display)),
                video_service::OPTION_PERSONAL_DISPLAY_PROBE,
                value,
            );
        }
    }

    pub(super) fn clear_personal_display_probe(&mut self) -> Option<PendingDisplay> {
        let pending = self.pending_personal_display.take()?;
        self.set_personal_display_probe(pending.display, "");
        Some(pending)
    }

    pub(super) async fn timeout_personal_display(&mut self) {
        let probe_sent = self
            .pending_personal_display
            .as_ref()
            .is_some_and(|pending| pending.probe_sent);
        let reason = if probe_sent {
            "等待控制端首个解码画面超时"
        } else {
            "采集与编码未在限时内输出新模式关键帧"
        };
        self.fail_personal_display(reason).await;
    }

    pub(super) async fn fail_personal_display(&mut self, reason: &str) {
        if let Some(pending) = self.clear_personal_display_probe() {
            let (message, restored) = match self
                .restore_personal_display(
                    pending.previous,
                    Some(pending.request_id),
                    pending.previous_display.as_deref(),
                )
                .await
            {
                Ok(()) => (format!("{reason}，已恢复原显示模式"), true),
                Err(error) => (format!("{reason}；恢复原显示模式失败：{error}"), false),
            };
            log::warn!("Personal display request {}: {message}", pending.request_id);
            if restored {
                if let Err(error) = self.send_personal_display_mode(None).await {
                    log::warn!("Read restored personal display mode: {error}");
                }
            }
            self.send(session::message(
                json!({
                    "type": "error", "op": "display", "request_id": pending.request_id,
                    "message": message
                })
                .to_string(),
            ))
            .await;
        }
    }

    async fn restore_personal_display(
        &mut self,
        previous: Option<DisplayMode>,
        request_id: Option<u64>,
        previous_display: Option<&str>,
    ) -> ResultType<()> {
        if let Some(previous) = previous {
            let target = self
                .extension_display
                .as_ref()
                .ok_or_else(|| anyhow!("会话虚拟屏已被移除"))?
                .target();
            tokio::task::spawn_blocking(move || target.update_mode(previous))
                .await??;
        } else {
            self.remove_personal_display().await?;
        }
        self.sync_personal_display(previous, request_id, previous_display)
            .await
    }

    async fn remove_personal_display(&mut self) -> ResultType<()> {
        if let Some(mut display) = self.extension_display.take() {
            let (result, display) =
                tokio::task::spawn_blocking(move || (display.remove(), display)).await?;
            if result.is_err() {
                self.extension_display = Some(display);
            }
            result?;
        }
        Ok(())
    }

    async fn sync_personal_display(
        &mut self,
        requested: Option<DisplayMode>,
        request_id: Option<u64>,
        previous_display: Option<&str>,
    ) -> ResultType<()> {
        let (displays, primary) = display_service::update_get_sync_displays_on_login().await?;
        let session_display = if let Some(display) = self.extension_display.as_ref() {
            displays
                .iter()
                .position(|item| display.matches(&item.name))
                .ok_or_else(|| anyhow!("会话虚拟屏尚未就绪"))?
        } else {
            primary
        };
        if let Some(mode) = requested {
            let info = displays
                .get(session_display)
                .ok_or_else(|| anyhow!("会话虚拟屏尚未就绪"))?;
            if (info.width, info.height) != (mode.width as i32, mode.height as i32) {
                bail!(
                    "采集端枚举到 {}×{}，申请的模式为 {}×{}",
                    info.width,
                    info.height,
                    mode.width,
                    mode.height
                );
            }
        }
        let target = previous_display
            .and_then(|name| displays.iter().position(|display| display.name == name))
            .unwrap_or(session_display);
        let server = self
            .server
            .upgrade()
            .ok_or_else(|| anyhow!("被控服务已停止"))?;
        if !self.switch_display_to(target, server) {
            bail!("无法切换到所选屏幕");
        }
        if let Some(message) = display_service::is_inited_msg() {
            self.send(message).await;
        }
        if let Some(message) =
            video_service::make_display_changed_msg(target, None, self.video_source())
        {
            self.send(message).await;
        }
        if let Some(request_id) = request_id {
            self.send(session::message(
                json!({
                    "type": "display_target", "display": target, "request_id": request_id
                })
                .to_string(),
            ))
            .await;
        }
        self.refresh_video_display(Some(target));
        Ok(())
    }

    pub(super) async fn send_personal_display_mode(
        &mut self,
        request_id: Option<u64>,
    ) -> ResultType<()> {
        let (target, mode) = if let Some(display) = self.extension_display.as_ref() {
            let target = display_service::get_sync_displays()
                .iter()
                .position(|item| display.matches(&item.name))
                .ok_or_else(|| anyhow!("会话虚拟屏尚未就绪"))?;
            let display = display.target();
            let mode = tokio::task::spawn_blocking(move || display.mode()).await??;
            (target, Some(mode))
        } else {
            (self.display_idx, None)
        };
        let (width, height, hz) = mode.map_or((0, 0, 0), |mode| (mode.width, mode.height, mode.hz));
        if let Some(pending) = self.pending_personal_display.as_ref() {
            if request_id == Some(pending.request_id)
                && (target != pending.display || mode != Some(pending.requested))
            {
                bail!("验证期间 Windows 显示模式已变化");
            }
        }
        self.send(session::message(
            json!({
                "type": "display", "enabled": mode.is_some(), "display": target,
                "width": width, "height": height, "hz": hz, "request_id": request_id
            })
            .to_string(),
        ))
        .await;
        Ok(())
    }
}
