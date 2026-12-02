use crate::client::Interface;
use base::message_proto::{video_frame, Chroma, EncodedVideoFrames, VideoFrame};
use hbb_common::{anyhow::anyhow, log, ResultType};
use jni::{
    objects::{GlobalRef, JClass, JMethodID, JObject, JString, JValue},
    signature::{Primitive, ReturnType},
    sys::{jboolean, jint, jlong, JNI_FALSE},
    JNIEnv, JavaVM,
};
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicI64, Ordering},
        Arc, Mutex, RwLock, Weak,
    },
    time::{Duration, Instant},
};

struct Bridge {
    vm: JavaVM,
    object: GlobalRef,
    queue: JMethodID,
}
struct Stats {
    round: u32,
    peer: String,
    bridge: Weak<Bridge>,
    display: usize,
    count: Arc<RwLock<usize>>,
    capacity: Arc<RwLock<Option<usize>>>,
    output: (i64, i32, i32, jint),
    started: Instant,
    decoder: Option<String>,
    frames: u64,
    micros: u64,
    probe: Option<(u64, i64)>,
}

impl Stats {
    fn texture_event(&self) -> serde_json::Value {
        let (texture, width, height, _) = self.output;
        serde_json::json!({"type":"video_texture", "display":self.display, "texture":texture, "width":width, "height":height, "round":self.round})
    }
}

lazy_static::lazy_static! {
    static ref BRIDGE: RwLock<Option<Arc<Bridge>>> = RwLock::new(None);
    static ref STATS: Mutex<HashMap<i64, Stats>> = Mutex::new(HashMap::new());
}
static NEXT_TOKEN: AtomicI64 = AtomicI64::new(1);

#[cfg(feature = "hwcodec")]
pub(crate) fn replay_textures(
    session: &crate::flutter::FlutterSession,
    session_id: &crate::flutter_ffi::SessionID,
) {
    let peer = session.get_id();
    let round = session.connection_round_state.lock().unwrap().current_round();
    session.push_event_to(
        "personal_connection_stage",
        &[("round", round.to_string()), ("stage", "attached".to_owned())],
        &[session_id],
    );
    let bridge = BRIDGE.read().unwrap();
    let Some(current) = bridge.as_ref() else {
        return;
    };
    for stats in STATS.lock().unwrap().values() {
        if stats.round == round
            && stats.peer == peer
            && stats.output.0 >= 0
            && stats.bridge.as_ptr() == Arc::as_ptr(current)
        {
            session.push_event_to(
                "personal_session",
                &[("json", stats.texture_event().to_string())],
                &[session_id],
            );
        }
    }
}

#[cfg(feature = "hwcodec")]
pub(super) struct Pipeline {
    decoder: Option<SurfaceDecoder>,
    round: u32,
    configuration: Option<(scrap::CodecFormat, Option<(i32, i32)>)>,
    count: Arc<RwLock<usize>>,
    capacity: Arc<RwLock<Option<usize>>>,
}

#[cfg(feature = "hwcodec")]
impl Pipeline {
    pub(super) fn new(count: Arc<RwLock<usize>>, capacity: Arc<RwLock<Option<usize>>>, round: u32) -> Self {
        Self {
            decoder: None,
            round,
            configuration: None,
            count,
            capacity,
        }
    }

    pub(super) fn reset(&mut self) {
        if let Some(decoder) = self.decoder.take() {
            drop(decoder);
            *self.capacity.write().unwrap() = None;
        }
        self.configuration = None;
    }

    pub(super) fn disable_for_configuration(&mut self, peer: &str, decoder_name: String) {
        self.decoder.take();
        *self.capacity.write().unwrap() = None;
        report_ram_decoder(peer, decoder_name);
    }

    pub(super) fn pending_probe(&self) -> Option<u64> {
        let token = self.decoder.as_ref()?.token;
        STATS
            .lock()
            .unwrap()
            .get(&token)?
            .probe
            .map(|probe| probe.0)
    }

    pub(super) fn handle<T: crate::ui_session_interface::InvokeUiSession>(
        &mut self,
        session: &crate::ui_session_interface::Session<T>,
        frame: &VideoFrame,
        handler: &mut super::VideoHandler,
        chroma: &Arc<RwLock<Option<Chroma>>>,
    ) -> ResultType<bool> {
        let display = frame.display as usize;
        let format = scrap::CodecFormat::from(frame);
        if handler.decoder.format() != format {
            handler.reset(Some(format));
        }
        let dimensions = session
            .lc
            .read()
            .unwrap()
            .peer_info
            .as_ref()
            .and_then(|peer| peer.displays.get(display))
            .map(|display| (display.width, display.height));
        let configuration = (format, dimensions);
        if self.configuration != Some(configuration) {
            self.reset();
            self.configuration = Some(configuration);
            let mime = match format {
                scrap::CodecFormat::H264 => Some("video/avc"),
                scrap::CodecFormat::H265 => Some("video/hevc"),
                _ => None,
            };
            if let (Some(mime), Some((width, height))) = (mime, dimensions) {
                self.decoder = SurfaceDecoder::open(
                    &session.get_id(),
                    self.round,
                    display,
                    mime,
                    width,
                    height,
                    self.count.clone(),
                    self.capacity.clone(),
                )?;
            }
            if self.decoder.is_none() {
                report_ram_decoder(&session.get_id(), handler.decoder.android_decoder_name());
            }
        }
        let Some(decoder) = self.decoder.as_ref() else {
            return Ok(false);
        };
        let frames = match frame.union.as_ref() {
            Some(video_frame::Union::H264s(frames)) | Some(video_frame::Union::H265s(frames)) => {
                frames
            }
            _ => {
                return Err(anyhow!(
                    "Android surface decoder received a different codec"
                ))
            }
        };
        decoder.submit(frames, frame.personal_display_probe)?;
        *chroma.write().unwrap() = Some(Chroma::I420);
        if handler.record {
            if let (Some(frame), Some((width, height))) = (frame.union.as_ref(), dimensions) {
                if let Some(recorder) = handler.recorder.lock().unwrap().as_mut() {
                    if let Err(error) = recorder.write_frame(frame, width as usize, height as usize)
                    {
                        hbb_common::throttled_log!(
                            Duration::from_secs(5),
                            warn,
                            "Record hardware decoded frame: {error}"
                        );
                    }
                }
            }
        }
        Ok(true)
    }
}

#[cfg(feature = "hwcodec")]
fn report_ram_decoder(peer: &str, decoder_name: String) {
    crate::personal::session::deliver(
        peer,
        &serde_json::json!({
            "type":"video_stats", "decoder":decoder_name, "path":"RAM 解码 → RGB → Flutter"
        })
        .to_string(),
    );
}

fn checked<T>(env: &mut JNIEnv<'_>, result: jni::errors::Result<T>) -> ResultType<T> {
    match result {
        Ok(value) => Ok(value),
        Err(error) => {
            if env.exception_check()? {
                let exception = env.exception_occurred()?;
                env.exception_clear()?;
                let message = env
                    .call_method(exception, "toString", "()Ljava/lang/String;", &[])?
                    .l()?;
                let message: String = env.get_string(&JString::from(message))?.into();
                return Err(anyhow!(message));
            }
            Err(error.into())
        }
    }
}

#[no_mangle]
pub extern "system" fn Java_ffi_FFI_setPersonalVideo(
    mut env: JNIEnv,
    _class: JClass,
    renderer: JObject,
    attached: jboolean,
) {
    let result = (|| -> ResultType<()> {
        let mut current = BRIDGE.write().unwrap();
        let same_renderer = match current.as_ref() {
            Some(bridge) => env.is_same_object(bridge.object.as_obj(), &renderer)?,
            None => false,
        };
        if attached == JNI_FALSE {
            if same_renderer {
                *current = None;
            }
            return Ok(());
        }
        if same_renderer {
            return Ok(());
        }
        let class = env.get_object_class(&renderer)?;
        let queue = env.get_method_id(class, "queue", "(JLjava/nio/ByteBuffer;ZJ)V");
        let queue = checked(&mut env, queue)?;
        *current = Some(Arc::new(Bridge {
            vm: env.get_java_vm()?,
            object: env.new_global_ref(renderer)?,
            queue,
        }));
        drop(current);
        #[cfg(feature = "hwcodec")]
        crate::personal::session::refresh_android_video_renderer(
            crate::flutter::sessions::get_sessions(),
        );
        Ok(())
    })();
    if let Err(error) = result {
        log::error!("Register Android video renderer: {error}");
    }
}

pub(super) struct SurfaceDecoder {
    token: i64,
    round: u32,
    bridge: Arc<Bridge>,
    peer: String,
    display: usize,
}

impl SurfaceDecoder {
    #[cfg(feature = "hwcodec")]
    pub(super) fn open(
        peer: &str,
        round: u32,
        display: usize,
        mime: &str,
        width: i32,
        height: i32,
        count: Arc<RwLock<usize>>,
        capacity: Arc<RwLock<Option<usize>>>,
    ) -> ResultType<Option<Self>> {
        if !scrap::codec::enable_hwcodec_option()
            || hbb_common::config::LocalConfig::get_option("personal-android-decoder") == "software"
        {
            return Ok(None);
        }
        let Some(bridge) = BRIDGE.read().unwrap().clone() else {
            return Ok(None);
        };
        let token = NEXT_TOKEN.fetch_add(1, Ordering::Relaxed);
        let decoder = Self {
            token,
            round,
            bridge,
            peer: peer.to_owned(),
            display,
        };
        STATS.lock().unwrap().insert(
            token,
            Stats {
                round,
                peer: peer.to_owned(),
                bridge: Arc::downgrade(&decoder.bridge),
                display,
                count,
                capacity,
                output: (-1, 0, 0, 0),
                started: Instant::now(),
                decoder: None,
                frames: 0,
                micros: 0,
                probe: None,
            },
        );
        let supported = {
            let mut env = decoder.bridge.vm.attach_current_thread_as_daemon()?;
            env.with_local_frame(8, |env| -> ResultType<bool> {
                let mime = env.new_string(mime)?;
                let result = env.call_method(
                    decoder.bridge.object.as_obj(),
                    "open",
                    "(JLjava/lang/String;II)Z",
                    &[
                        JValue::Long(token),
                        JValue::Object(&mime),
                        JValue::Int(width),
                        JValue::Int(height),
                    ],
                );
                Ok(checked(env, result)?.z()?)
            })?
        };
        if supported {
            Ok(Some(decoder))
        } else {
            Ok(None)
        }
    }

    pub(super) fn submit(&self, frames: &EncodedVideoFrames, request_id: u64) -> ResultType<()> {
        if request_id != 0 {
            if let (Some(frame), Some(stats)) = (
                frames.frames.first(),
                STATS.lock().unwrap().get_mut(&self.token),
            ) {
                stats.probe = Some((request_id, frame.pts.saturating_mul(1000)));
            }
        }
        let mut env = self.bridge.vm.attach_current_thread_as_daemon()?;
        env.with_local_frame(8, |env| -> ResultType<()> {
            for frame in &frames.frames {
                // Kotlin copies the compressed packet before this borrowed buffer expires.
                let buffer = unsafe {
                    env.new_direct_byte_buffer(frame.data.as_ptr() as *mut u8, frame.data.len())
                }?;
                let args = [
                    JValue::Long(self.token).as_jni(),
                    JValue::Object(&buffer).as_jni(),
                    JValue::Bool(frame.key.into()).as_jni(),
                    JValue::Long(frame.pts.saturating_mul(1000)).as_jni(),
                ];
                // Cached on the same object's class using the exact (long, buffer, bool, long)
                // signature. The global object reference keeps that class/method ID alive.
                let result = unsafe {
                    env.call_method_unchecked(
                        self.bridge.object.as_obj(),
                        self.bridge.queue,
                        ReturnType::Primitive(Primitive::Void),
                        &args,
                    )
                };
                checked(env, result)?;
                env.delete_local_ref(buffer)?;
            }
            Ok(())
        })
    }
}

impl Drop for SurfaceDecoder {
    fn drop(&mut self) {
        STATS.lock().unwrap().remove(&self.token);
        let result = (|| -> ResultType<()> {
            let mut env = self.bridge.vm.attach_current_thread_as_daemon()?;
            env.with_local_frame(8, |env| -> ResultType<()> {
                let result = env.call_method(
                    self.bridge.object.as_obj(),
                    "close",
                    "(J)V",
                    &[JValue::Long(self.token)],
                );
                checked(env, result)?;
                Ok(())
            })
        })();
        if let Err(error) = result {
            log::warn!("Close Android video decoder: {error}");
        }
        crate::personal::session::deliver(
            &self.peer,
            &serde_json::json!({"type":"video_texture", "display":self.display, "texture":-1, "round":self.round})
                .to_string(),
        );
    }
}

#[no_mangle]
pub extern "system" fn Java_ffi_FFI_onPersonalVideoSubmitted(
    _env: JNIEnv,
    _class: JClass,
    token: jlong,
    texture: jlong,
    width: jint,
    height: jint,
    pts: jlong,
    estimated_fps: jint,
) {
    let (peer, texture_event, confirm) = {
        let mut stats = STATS.lock().unwrap();
        let Some(stats) = stats.get_mut(&token) else {
            return;
        };
        let confirm = if stats.probe.is_some_and(|(_, first_pts)| pts >= first_pts) {
            stats.probe.take().map(|(request, _)| request)
        } else {
            None
        };
        *stats.count.write().unwrap() += 1;
        let (old_texture, old_width, old_height, _) = stats.output;
        let changed = (old_texture, old_width, old_height) != (texture, width, height);
        if stats.output != (texture, width, height, estimated_fps) {
            stats.output = (texture, width, height, estimated_fps);
            *stats.capacity.write().unwrap() =
                (estimated_fps > 0).then_some(estimated_fps as usize);
        }
        if !changed && confirm.is_none() {
            return;
        }
        let event = changed.then(|| (stats.bridge.clone(), stats.texture_event()));
        (stats.peer.clone(), event, confirm)
    };
    if let Some((owner, event)) = texture_event {
        let bridge = BRIDGE.read().unwrap();
        if bridge
            .as_ref()
            .is_some_and(|current| owner.as_ptr() == Arc::as_ptr(current))
        {
            crate::personal::session::deliver(&peer, &event.to_string());
        }
    }
    if let Some(request) = confirm {
        if let Some(session) = crate::flutter::sessions::get_session_by_peer_id(
            peer,
            hbb_common::rendezvous_proto::ConnType::DEFAULT_CONN,
        ) {
            session.send(super::Data::Message(
                crate::personal::session::display_confirmation(
                    request,
                    width.max(0) as usize,
                    height.max(0) as usize,
                ),
            ));
        }
    }
}

#[no_mangle]
pub extern "system" fn Java_ffi_FFI_onPersonalVideoRendered(
    mut env: JNIEnv,
    _class: JClass,
    token: jlong,
    micros: jlong,
    decoder: JString,
) {
    let mut stats = STATS.lock().unwrap();
    let Some(stats) = stats.get_mut(&token) else {
        return;
    };
    stats.frames += 1;
    stats.micros += micros.max(0) as u64;
    if stats.decoder.is_none() {
        match env.get_string(&decoder) {
            Ok(value) => stats.decoder = Some(value.into()),
            Err(error) => {
                hbb_common::throttled_log!(
                    Duration::from_secs(5),
                    warn,
                    "Read Android codec name: {error}"
                );
            }
        }
    }
}

#[cfg(feature = "hwcodec")]
pub(super) fn publish_render_stats(peer: &str) {
    let events: Vec<_> = STATS
        .lock()
        .unwrap()
        .values_mut()
        .filter(|stats| stats.peer == peer)
        .filter_map(|stats| {
            let decoder = stats.decoder.as_ref()?;
            let now = Instant::now();
            let elapsed = now.duration_since(stats.started).as_secs_f64();
            stats.started = now;
            let frames = std::mem::take(&mut stats.frames);
            let micros = std::mem::take(&mut stats.micros);
            let decode_ms = (frames > 0).then(|| micros as f64 / frames as f64 / 1000.0);
            Some(serde_json::json!({
                "type":"video_stats", "display":stats.display, "decoder":decoder,
                "path":"MediaCodec → Surface → Texture", "fps":frames as f64 / elapsed,
                "decode_ms":decode_ms
            }))
        })
        .collect();
    for event in events {
        crate::personal::session::deliver(peer, &event.to_string());
    }
}

#[no_mangle]
pub extern "system" fn Java_ffi_FFI_onPersonalVideoSurface(
    _env: JNIEnv,
    _class: JClass,
    token: jlong,
) {
    let target = STATS
        .lock()
        .unwrap()
        .get(&token)
        .map(|stats| (stats.peer.clone(), stats.display));
    if let Some((peer, display)) = target {
        refresh_surface_display(peer, display);
    }
}

fn refresh_surface_display(peer: String, display: usize) {
    if let Some(session) = crate::flutter::sessions::get_session_by_peer_id(
        peer,
        hbb_common::rendezvous_proto::ConnType::DEFAULT_CONN,
    ) {
        session.refresh_video(display as _);
    }
}

#[no_mangle]
pub extern "system" fn Java_ffi_FFI_onPersonalVideoError(
    mut env: JNIEnv,
    _class: JClass,
    token: jlong,
    message: JString,
) {
    let target = STATS
        .lock()
        .unwrap()
        .get(&token)
        .map(|stats| (stats.peer.clone(), stats.display));
    if let Some((peer, display)) = target {
        match env.get_string(&message) {
            Ok(message) => {
                let message: String = message.into();
                log::error!("Android hardware decoder: {message}");
                crate::personal::session::deliver(&peer, &serde_json::json!({"type":"error", "message":format!("Android 硬解失败：{message}")}).to_string());
            }
            Err(error) => log::error!("Read Android decoder failure: {error}"),
        }
        refresh_surface_display(peer, display);
    }
}
