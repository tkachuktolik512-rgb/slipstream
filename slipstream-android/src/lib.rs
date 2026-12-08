//! slipstream's CarPlay core for the Android app. The app owns Bluetooth, WiFi, the screen and
//! input; this runs iAP2, the CarPlay handshake and AirPlay between them. The JNI surface is
//! `io.github.cfraz89.slipstream.Native`.

mod logcat;
mod report;
pub mod session;

use std::collections::HashMap;
use std::os::fd::FromRawFd;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use jni::objects::{GlobalRef, JByteArray, JByteBuffer, JClass, JObject, JString, JValue};
use jni::sys::{jboolean, jint, jlong};
use jni::{JNIEnv, JavaVM};
use libslipstream::airplay::VideoCodec;
use libslipstream::carplay_init::{DeviceIdentity, TouchEvent, TouchEventType, WifiCredentials};

use crate::session::{JoinedWifi, Platform, SessionCtl, SessionParams, VideoConfig};

fn runtime() -> &'static tokio::runtime::Runtime {
    static RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .thread_name("slipstream")
            .build()
            .expect("tokio runtime")
    })
}

// One attempt per explicit arm. Both starting and rearming are serialized by
// the sessions mutex so a reset cannot allow two concurrent native sessions.
static ATTEMPTED: AtomicBool = AtomicBool::new(false);

fn sessions() -> &'static Mutex<HashMap<jlong, Arc<SessionCtl>>> {
    static SESSIONS: OnceLock<Mutex<HashMap<jlong, Arc<SessionCtl>>>> = OnceLock::new();
    SESSIONS.get_or_init(Default::default)
}

fn session(handle: jlong) -> Option<Arc<SessionCtl>> {
    sessions().lock().unwrap().get(&handle).cloned()
}

/// The app's `Native.Callbacks` for one session.
struct JavaPlatform {
    vm: JavaVM,
    callbacks: GlobalRef,
}

impl JavaPlatform {
    fn call(&self, name: &str, sig: &str, args: &[JValue]) {
        let result = self.vm.attach_current_thread_as_daemon().and_then(|mut env| {
            let result = env.call_method(&self.callbacks, name, sig, args);
            if env.exception_check().unwrap_or(false) {
                let _ = env.exception_describe();
                let _ = env.exception_clear();
            }
            result
        });
        if let Err(e) = result {
            tracing::warn!("Callback {name} failed: {e}");
        }
    }

    fn call_strings(&self, name: &str, sig: &str, strings: &[Option<&str>]) {
        let Ok(env) = self.vm.attach_current_thread_as_daemon() else {
            return;
        };
        let objects: Vec<JObject> = strings
            .iter()
            .map(|s| match s {
                Some(s) => env.new_string(s).map(JObject::from).unwrap_or_default(),
                None => JObject::null(),
            })
            .collect();
        let args: Vec<JValue> = objects.iter().map(JValue::Object).collect();
        self.call(name, sig, &args);
    }
}

impl Platform for JavaPlatform {
    fn join_wifi(&self, creds: &WifiCredentials) {
        let accessory = &creds.accessory;
        self.call_strings(
            "identified",
            "(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)V",
            &[
                accessory.name.as_deref(),
                accessory.model.as_deref(),
                accessory.manufacturer.as_deref(),
                accessory.vehicle.as_deref(),
            ],
        );
        self.call_strings(
            "joinWifi",
            "(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)V",
            &[
                Some(&creds.ssid),
                creds.passphrase.as_deref(),
                creds.bssid.as_deref(),
            ],
        );
    }

    fn start_video(&self, video: &VideoConfig) {
        let (vx, vy, vw, vh) = video.view;
        self.call(
            "startVideo",
            "(IIIIIIIZ)V",
            &[
                JValue::Int(video.width as jint),
                JValue::Int(video.height as jint),
                JValue::Int(video.fps as jint),
                JValue::Int(vx as jint),
                JValue::Int(vy as jint),
                JValue::Int(vw as jint),
                JValue::Int(vh as jint),
                JValue::Bool(video.codec.is_hevc() as jboolean),
            ],
        );
    }

    fn request_keyframe(&self) {
        self.call("requestKeyframe", "()V", &[]);
    }

    fn touch(&self, event: &TouchEvent) {
        let action = match event.event_type {
            TouchEventType::Down => 0,
            TouchEventType::Up => 1,
            TouchEventType::Motion => 2,
        };
        self.call(
            "touch",
            "(IIFF)V",
            &[
                JValue::Int(action),
                JValue::Int(event.slot as jint),
                JValue::Float(event.x as f32),
                JValue::Float(event.y as f32),
            ],
        );
    }

    fn key(&self, event: libslipstream::hid::KeyEvent) {
        self.call(
            "key",
            "(IZ)V",
            &[JValue::Int(event.code as jint), JValue::Bool(event.down as jboolean)],
        );
    }
}

fn string(env: &mut JNIEnv, s: &JString) -> Option<String> {
    if s.is_null() {
        return None;
    }
    env.get_string(s).ok().map(Into::into)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_cfraz89_slipstream_Native_init(
    mut env: JNIEnv,
    _class: JClass,
    homekit_path: JString,
    reporter: JObject,
) {
    if let Ok(vm) = env.get_java_vm() {
        let reporter = (!reporter.is_null())
            .then(|| env.new_global_ref(&reporter).ok())
            .flatten();
        report::set(vm, reporter);
    }
    report::catch_panics();
    logcat::init();
    if let Some(path) = string(&mut env, &homekit_path) {
        if let Err(e) = libslipstream::airplay::init_homekit_storage(std::path::Path::new(&path)) {
            tracing::warn!("No HomeKit storage ({e}); pairing from scratch every run");
        }
    }
}

/// Start a session on `iap_fd`, the app's end of its RFCOMM relay; ownership passes here.
/// `codec` is 0 for whatever the accessory implies, 1 for H264, 2 for HEVC.
#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_cfraz89_slipstream_Native_startSession(
    mut env: JNIEnv,
    _class: JClass,
    callbacks: JObject,
    iap_fd: jint,
    name: JString,
    bluetooth_address: JString,
    codec: jint,
) -> jlong {
    static NEXT: AtomicI64 = AtomicI64::new(1);
    // SAFETY: the app hands over a socket fd it no longer uses.
    let iap = unsafe { std::os::unix::net::UnixStream::from_raw_fd(iap_fd) };
    let (Ok(vm), Ok(callbacks)) = (env.get_java_vm(), env.new_global_ref(callbacks)) else {
        return 0;
    };
    let name = string(&mut env, &name).unwrap_or_else(|| String::from("slipstream"));
    let address = string(&mut env, &bluetooth_address).unwrap_or_default();
    let params = SessionParams {
        identity: DeviceIdentity {
            name,
            bluetooth_address: address.to_lowercase(),
        },
        bluetooth_id: address.to_uppercase(),
        codec: match codec {
            1 => Some(VideoCodec::H264),
            2 => Some(VideoCodec::Hevc),
            _ => None,
        },
    };

    let handle = NEXT.fetch_add(1, Ordering::Relaxed);
    let ctl = Arc::new(SessionCtl::default());
    {
        let mut active = sessions().lock().unwrap();
        if !active.is_empty() || ATTEMPTED.swap(true, Ordering::AcqRel) {
            tracing::warn!("BMW TEST 09C: subsequent native connection blocked; manual reset required");
            return 0;
        }
        active.insert(handle, ctl.clone());
    }
    let platform = Arc::new(JavaPlatform { vm, callbacks });

    runtime().spawn(async move {
        let result = async {
            iap.set_nonblocking(true)?;
            let iap = tokio::net::UnixStream::from_std(iap)?;
            tokio::select! {
                result = session::run(platform.clone(), ctl.clone(), iap, params) => result,
                _ = ctl.cancel.cancelled() => Err(eyre::eyre!("Stopped")),
            }
        }
        .await;
        if let Err(e) = &result {
            tracing::warn!("Session ended: {e}");
        }
        sessions().lock().unwrap().remove(&handle);
        let error = result.err().map(|e| e.to_string());
        platform.call_strings("ended", "(Ljava/lang/String;)V", &[error.as_deref()]);
    });
    handle
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_cfraz89_slipstream_Native_stopSession(
    _env: JNIEnv,
    _class: JClass,
    handle: jlong,
) {
    if let Some(ctl) = session(handle) {
        ctl.cancel.cancel();
    }
}

/// `iface` null means the join failed, with `detail` saying why; otherwise `detail` is the MAC
/// the interface joined with.
#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_cfraz89_slipstream_Native_wifiJoined(
    mut env: JNIEnv,
    _class: JClass,
    handle: jlong,
    iface: JString,
    detail: JString,
) {
    let Some(ctl) = session(handle) else { return };
    let detail = string(&mut env, &detail).unwrap_or_default();
    let result = match string(&mut env, &iface) {
        Some(iface) => Ok(JoinedWifi { iface, mac: detail }),
        None => Err(detail),
    };
    ctl.wifi_joined(result);
}

/// One encoder output buffer. Blocks while the accessory is behind.
#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_cfraz89_slipstream_Native_pushFrame(
    env: JNIEnv,
    _class: JClass,
    handle: jlong,
    buffer: JByteBuffer,
    offset: jint,
    size: jint,
    keyframe: jboolean,
    codec_config: jboolean,
) {
    let Some(ctl) = session(handle) else { return };
    let (Ok(ptr), Ok(capacity)) = (
        env.get_direct_buffer_address(&buffer),
        env.get_direct_buffer_capacity(&buffer),
    ) else {
        return;
    };
    let (offset, size) = (offset as usize, size as usize);
    if offset + size > capacity {
        return;
    }
    // SAFETY: a direct buffer of `capacity` bytes that the encoder keeps until this returns.
    let data = unsafe { std::slice::from_raw_parts(ptr.add(offset), size) };
    ctl.push_frame(data, keyframe != 0, codec_config != 0);
}


/// The UI may show the armed/used state even after a native session ended.
#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_cfraz89_slipstream_Native_connectionGuardUsed(
    _env: JNIEnv, _class: JClass,
) -> jboolean {
    ATTEMPTED.load(Ordering::Acquire) as jboolean
}

/// Rearm once, only when no native session is active. Called by the service
/// exclusively after the user requests Retry and its cooldown has elapsed.
#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_cfraz89_slipstream_Native_resetConnectionGuard(
    _env: JNIEnv, _class: JClass,
) -> jboolean {
    let active = sessions().lock().unwrap();
    if !active.is_empty() { return 0; }
    ATTEMPTED.store(false, Ordering::Release);
    tracing::info!("BMW CHECK: manual guard reset; one attempt permitted");
    1
}


/// TEST28: only explicitly observed Android state; negative integers mean unknown.
#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_cfraz89_slipstream_Native_updateTelephony(
    mut env: JNIEnv, _class: JClass, handle: jlong, enabled: jboolean,
    idle: jint, signal: jint, registration: jint, airplane: jint, carrier: JString, cellular: jint,
) {
    let Some(ctl) = session(handle) else { return; };
    if enabled == 0 { ctl.telephony.replace(None); return; }
    let bool_value = |n: jint| match n { 0 => Some(false), 1 => Some(true), _ => None };
    let bounded = |n: jint, max: u8| u8::try_from(n).ok().filter(|v| *v <= max);
    let carrier = string(&mut env, &carrier).filter(|s| !s.is_empty() && s.len() <= 256 && !s.contains('\0'));
    ctl.telephony.replace(Some(libslipstream::telephony::Snapshot {
        idle: bool_value(idle),
        signal: bounded(signal, 5),
        registration: bounded(registration, 6),
        airplane: bool_value(airplane),
        carrier,
        cellular: bool_value(cellular),
    }));
}

/// Metadata only: no audio samples, permissions or transport changes here.
#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_cfraz89_slipstream_Native_updateNowPlaying(
    mut env: JNIEnv, _class: JClass, handle: jlong, status: jint,
    title: JString, artist: JString, duration: jlong, position: jlong, app_name: JString,
) {
    use libslipstream::now_playing::{Playback,Snapshot};
    let Some(ctl)=session(handle) else { return };
    let playback=match status {
        0=>Playback::Stopped,
        1=>Playback::Playing,
        2=>Playback::Paused,
        _=>{ctl.now_playing.replace(None);return;}
    };
    // Bound data before retaining it. Android passes at most 240 UTF-16 code units.
    let mut field=|s:&JString| string(&mut env,s).filter(|s|s.len()<=1024);
    let title=field(&title);
    let artist=field(&artist);
    let app_name=field(&app_name);
    ctl.now_playing.replace(Some(Snapshot {
        title, artist, duration_ms:u32::try_from(duration).ok(),
        position_ms:u32::try_from(position).ok(),playback:Some(playback),app_name,
    }));
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_cfraz89_slipstream_Native_requestAudioProbe(
    _env: JNIEnv, _class: JClass, handle:jlong
)->jboolean {
    session(handle).is_some_and(|s|s.media_output.request()) as jboolean
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_cfraz89_slipstream_Native_pushMediaAudio(
    env: JNIEnv, _class: JClass, handle:jlong, pcm:JByteArray, offset:jint, size:jint
)->jboolean {
    let Some(ctl)=session(handle)else{return 0;};
    if offset<0||size<=0||size>38400||size%4!=0{return 0;}
    let Ok(len)=env.get_array_length(&pcm)else{return 0;};
    if len>38416||offset.checked_add(size).is_none_or(|end|end>len){return 0;}
    let Ok(bytes)=env.convert_byte_array(&pcm)else{return 0;};
    ctl.media_output.observe_pcm(&bytes[offset as usize..(offset+size) as usize]) as jboolean
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_cfraz89_slipstream_Native_flushMediaAudio(
    _env:JNIEnv,_class:JClass,handle:jlong
){
    if let Some(ctl)=session(handle){ctl.media_output.flush();}
}
