use super::*;
use hbb_common::{bail, log, tokio::sync::mpsc};
use jni::{
    objects::{JByteBuffer, JClass},
    sys::{jboolean, jlong, JNI_FALSE, JNI_TRUE},
    JNIEnv,
};
use std::sync::Mutex;

type PcmFrame = [i16; FRAME_SAMPLES];
static SOURCE: Mutex<Option<(u64, mpsc::Sender<PcmFrame>)>> = Mutex::new(None);

pub(crate) struct Capture {
    pub(crate) run: u64,
    input: mpsc::Receiver<PcmFrame>,
    encoder: Encoder,
}

impl Capture {
    pub(crate) fn start(run: u64) -> ResultType<Self> {
        let mut source = SOURCE.lock().unwrap();
        if source.is_some() {
            bail!("手机麦克风已被另一个远控会话使用");
        }
        let encoder = encoder()?;
        let (tx, input) = mpsc::channel(QUEUE_FRAMES);
        *source = Some((run, tx));
        Ok(Self {
            run,
            input,
            encoder,
        })
    }

    pub(crate) async fn next(capture: &mut Option<Self>) -> ResultType<Message> {
        let Some(capture) = capture.as_mut() else {
            return std::future::pending().await;
        };
        let Some(pcm) = capture.input.recv().await else {
            bail!("手机录音数据源已关闭");
        };
        Ok(audio_message(encode(
            &mut capture.encoder,
            capture.run,
            &pcm,
        )?))
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        let mut source = SOURCE.lock().unwrap();
        if source.as_ref().is_some_and(|(run, _)| *run == self.run) {
            source.take();
        }
    }
}

#[no_mangle]
extern "system" fn Java_ffi_FFI_onPersonalMicPcm(
    env: JNIEnv,
    _class: JClass,
    run: jlong,
    buffer: JByteBuffer,
) -> jboolean {
    let source = SOURCE.lock().unwrap();
    let Some((active, sender)) = source.as_ref() else {
        return JNI_FALSE;
    };
    if *active != run as u64 || sender.is_closed() {
        return JNI_FALSE;
    }
    if env.get_direct_buffer_capacity(&buffer).ok() != Some(FRAME_SAMPLES * 2) {
        log::warn!("Invalid Android microphone PCM buffer length");
        return JNI_FALSE;
    }
    let Ok(data) = env.get_direct_buffer_address(&buffer) else {
        log::warn!("Android microphone PCM buffer is not direct");
        return JNI_FALSE;
    };
    let bytes = unsafe { std::slice::from_raw_parts(data, FRAME_SAMPLES * 2) };
    let pcm = std::array::from_fn(|i| i16::from_ne_bytes([bytes[i * 2], bytes[i * 2 + 1]]));
    match sender.try_send(pcm) {
        Ok(()) => JNI_TRUE,
        Err(mpsc::error::TrySendError::Full(_)) => {
            hbb_common::throttled_log!(
                std::time::Duration::from_secs(5),
                debug,
                "Android microphone PCM queue is full"
            );
            JNI_TRUE
        }
        Err(mpsc::error::TrySendError::Closed(_)) => JNI_FALSE,
    }
}
