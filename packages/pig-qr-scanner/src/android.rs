//! Native Android QR code scanner component (`Camera2ScannerView` + `rqrr`).
//!
//! Uses `android.hardware.camera2` via our bundled zero-dependency helper
//! (`android/libs/pig-camera2.jar`):
//! - Prefers rear logical multi-camera (`REQUEST_AVAILABLE_CAPABILITIES_LOGICAL_MULTI_CAMERA`)
//!   so modern phones automatically switch to macro/ultrawide when close to a screen.
//! - Configures continuous autofocus, tap-to-focus metering regions, live torch,
//!   aspect-ratio center-crop preview transform, and background `ImageReader(YUV_420_888)`
//!   luminance extraction.
//! - Runs pure-Rust `rqrr` decoding on a dedicated Rust worker thread.

use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use nsh::jni::JNIEnv;
use nsh::jni::objects::{GlobalRef, JByteArray, JClass, JObject, JObjectArray, JString, JValue};
use nsh::permissions::{self, Permission};
use nsh::proxy::{self, Proxy};
use nsh::{ComponentContext, Components, NativeComponent};
use nsh_core::JsonValue;

use crate::SCANNER_COMPONENT;
use crate::decoder::decode_grayscale;

const CAMERA_PERMISSION: &str = "android.permission.CAMERA";
const SCANNER_CLASS_DOT: &str = "com.pigcode.qr.Camera2ScannerView";
const CALLBACK_IFACE_DOT: &str = "com.pigcode.qr.Camera2ScannerView$Callback";
const DUPLICATE_COOLDOWN: Duration = Duration::from_secs(2);

struct FrameJob {
    luma: Vec<u8>,
    width: usize,
    height: usize,
}

struct SharedState {
    active: AtomicBool,
    paused_after_scan: AtomicBool,
    busy_decoding: AtomicBool,
    last_code: Mutex<Option<(String, Instant)>>,
    frame_tx: mpsc::SyncSender<FrameJob>,
}

pub fn available() -> bool {
    let raw_ctx = ndk_context::android_context().context();
    if raw_ctx.is_null() {
        return false;
    }
    nsh::with_env(|env| {
        // SAFETY: `raw_ctx` is a process-global Android Application Context reference
        // initialized once by NSH; `ManuallyDrop` ensures we never delete that ref.
        let ctx = std::mem::ManuallyDrop::new(unsafe { JObject::from_raw(raw_ctx.cast()) });
        let service_name = env.new_string("camera")?;
        let manager = env
            .call_method(
                &*ctx,
                "getSystemService",
                "(Ljava/lang/String;)Ljava/lang/Object;",
                &[JValue::Object(&service_name)],
            )?
            .l()?;
        if manager.is_null() {
            return Ok(false);
        }
        let ids_obj = env
            .call_method(&manager, "getCameraIdList", "()[Ljava/lang/String;", &[])?
            .l()?;
        if ids_obj.is_null() {
            return Ok(false);
        }
        let ids = JObjectArray::from(ids_obj);
        let len = env.get_array_length(&ids)?;
        Ok(len > 0)
    })
    .unwrap_or(false)
}

pub async fn request_permission() -> bool {
    match permissions::state(CAMERA_PERMISSION) {
        Ok(Permission::Granted) => true,
        Ok(Permission::Denied | Permission::Undeclared) => false,
        Ok(_) => match permissions::request(&[CAMERA_PERMISSION]).await {
            Ok(states) => states.first() == Some(&Permission::Granted),
            Err(_) => false,
        },
        Err(_) => false,
    }
}

pub fn register(components: &Components) {
    components.register(
        SCANNER_COMPONENT,
        Rc::new(|context: ComponentContext| -> Box<dyn NativeComponent> {
            Box::new(AndroidQrScanner::new(context))
        }),
    );
}

struct AndroidQrScanner {
    view: GlobalRef,
    is_camera_view: bool,
    shared: Arc<SharedState>,
    _callback_proxy: Option<Proxy>,
}

impl AndroidQrScanner {
    fn new(context: ComponentContext) -> Self {
        let (frame_tx, frame_rx) = mpsc::sync_channel::<FrameJob>(1);
        let shared = Arc::new(SharedState {
            active: AtomicBool::new(true),
            paused_after_scan: AtomicBool::new(false),
            busy_decoding: AtomicBool::new(false),
            last_code: Mutex::new(None),
            frame_tx,
        });

        let worker_shared = Arc::clone(&shared);
        let worker_ctx = context.clone();
        std::thread::Builder::new()
            .name("pig-qr-decode".to_owned())
            .spawn(move || {
                while let Ok(job) = frame_rx.recv() {
                    if worker_shared.active.load(Ordering::Acquire)
                        && !worker_shared.paused_after_scan.load(Ordering::Acquire)
                        && let Some(code) = decode_grayscale(&job.luma, job.width, job.height)
                    {
                        let now = Instant::now();
                        let should_emit = {
                            let mut last = worker_shared
                                .last_code
                                .lock()
                                .unwrap_or_else(|e| e.into_inner());
                            let is_dup = last.as_ref().is_some_and(|(prev, at)| {
                                prev == &code && now.duration_since(*at) < DUPLICATE_COOLDOWN
                            });
                            if is_dup {
                                false
                            } else {
                                *last = Some((code.clone(), now));
                                true
                            }
                        };
                        if should_emit {
                            worker_shared
                                .paused_after_scan
                                .store(true, Ordering::Release);
                            worker_ctx.emit("scan", serde_json::json!({ "code": code }));
                        }
                    }
                    worker_shared.busy_decoding.store(false, Ordering::Release);
                }
            })
            .ok();

        match context.with_env(|env| create_camera2_view(env, &context, Arc::clone(&shared))) {
            Ok((view, proxy)) => Self {
                view,
                is_camera_view: true,
                shared,
                _callback_proxy: Some(proxy),
            },
            Err(err) => {
                log::warn!("pig-qr-scanner: failed to create Camera2ScannerView: {err}");
                context.emit(
                    "error",
                    serde_json::json!({ "message": format!("Camera2 view init failed: {err}") }),
                );
                let fallback = context
                    .with_env(|env| {
                        let v = env.new_object(
                            "android/view/View",
                            "(Landroid/content/Context;)V",
                            &[JValue::Object(context.android_context().as_obj())],
                        )?;
                        env.new_global_ref(v)
                    })
                    .expect("fallback android.view.View");
                Self {
                    view: fallback,
                    is_camera_view: false,
                    shared,
                    _callback_proxy: None,
                }
            }
        }
    }
}

impl NativeComponent for AndroidQrScanner {
    fn view(&self) -> &GlobalRef {
        &self.view
    }

    fn set_prop(&mut self, env: &mut JNIEnv<'_>, name: &str, value: Option<&JsonValue>) {
        match name {
            "active" => {
                let active = value.and_then(JsonValue::as_bool).unwrap_or(true);
                self.shared.active.store(active, Ordering::Release);
                if active {
                    self.shared
                        .paused_after_scan
                        .store(false, Ordering::Release);
                }
                if self.is_camera_view {
                    let _ = env.call_method(
                        self.view.as_obj(),
                        "setActive",
                        "(Z)V",
                        &[JValue::Bool(u8::from(active))],
                    );
                }
            }
            "torch" => {
                let on = value.and_then(JsonValue::as_bool).unwrap_or(false);
                if self.is_camera_view {
                    let _ = env.call_method(
                        self.view.as_obj(),
                        "setTorch",
                        "(Z)V",
                        &[JValue::Bool(u8::from(on))],
                    );
                }
            }
            _ => {}
        }
    }

    fn command(&mut self, env: &mut JNIEnv<'_>, name: &str, _args: &JsonValue) {
        if name == "resume" {
            self.shared
                .paused_after_scan
                .store(false, Ordering::Release);
            *self
                .shared
                .last_code
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = None;
            if self.is_camera_view {
                let _ = env.call_method(
                    self.view.as_obj(),
                    "setActive",
                    "(Z)V",
                    &[JValue::Bool(1)],
                );
            }
        }
    }

    fn destroy(&mut self, env: &mut JNIEnv<'_>) {
        self.shared.active.store(false, Ordering::Release);
        if self.is_camera_view {
            let _ = env.call_method(
                self.view.as_obj(),
                "setCallback",
                "(Lcom/pigcode/qr/Camera2ScannerView$Callback;)V",
                &[JValue::Object(&JObject::null())],
            );
            let _ = env.call_method(self.view.as_obj(), "release", "()V", &[]);
        }
        self._callback_proxy = None;
    }
}

fn load_app_class<'local>(
    env: &mut JNIEnv<'local>,
    android_context: &JObject<'_>,
    dot_name: &str,
) -> nsh::jni::errors::Result<JClass<'local>> {
    let loader = env
        .call_method(
            android_context,
            "getClassLoader",
            "()Ljava/lang/ClassLoader;",
            &[],
        )?
        .l()?;
    let name_jstr = env.new_string(dot_name)?;
    let cls_obj = env
        .call_method(
            &loader,
            "loadClass",
            "(Ljava/lang/String;)Ljava/lang/Class;",
            &[JValue::Object(&name_jstr)],
        )?
        .l()?;
    Ok(JClass::from(cls_obj))
}

fn create_camera2_view(
    env: &mut JNIEnv<'_>,
    context: &ComponentContext,
    shared: Arc<SharedState>,
) -> nsh::jni::errors::Result<(GlobalRef, Proxy)> {
    let android_ctx = context.android_context().as_obj();
    let cls = load_app_class(env, android_ctx, SCANNER_CLASS_DOT)?;
    let view = env.new_object(
        cls,
        "(Landroid/content/Context;)V",
        &[JValue::Object(android_ctx)],
    )?;
    let view_ref = env.new_global_ref(&view)?;

    let ctx_for_cb = context.clone();
    let shared_for_cb = Arc::clone(&shared);
    let cb_proxy = proxy::implement(env, &[CALLBACK_IFACE_DOT], move |env, method, args| {
        match method {
            "onLumaFrame" => {
                handle_luma_frame(env, args, &shared_for_cb);
            }
            "onError" => {
                if let Ok(obj) = env.get_object_array_element(args, 0)
                    && !obj.is_null()
                    && let Ok(msg) = env.get_string(&JString::from(obj))
                {
                    ctx_for_cb.emit("error", serde_json::json!({ "message": msg.to_string_lossy() }));
                }
            }
            _ => {}
        }
        Ok(None)
    })?;

    env.call_method(
        &view,
        "setCallback",
        "(Lcom/pigcode/qr/Camera2ScannerView$Callback;)V",
        &[JValue::Object(cb_proxy.as_obj())],
    )?;

    Ok((view_ref, cb_proxy))
}

fn handle_luma_frame(
    env: &mut JNIEnv<'_>,
    args: &JObjectArray<'_>,
    shared: &Arc<SharedState>,
) {
    if !shared.active.load(Ordering::Acquire) || shared.paused_after_scan.load(Ordering::Acquire) {
        return;
    }
    if shared.busy_decoding.swap(true, Ordering::AcqRel) {
        return;
    }

    let extracted = (|| -> nsh::jni::errors::Result<Option<FrameJob>> {
        let data_obj = env.get_object_array_element(args, 0)?;
        let width_obj = env.get_object_array_element(args, 1)?;
        let height_obj = env.get_object_array_element(args, 2)?;
        if data_obj.is_null() || width_obj.is_null() || height_obj.is_null() {
            return Ok(None);
        }
        let width = env.call_method(&width_obj, "intValue", "()I", &[])?.i()?.max(0) as usize;
        let height = env.call_method(&height_obj, "intValue", "()I", &[])?.i()?.max(0) as usize;
        let luma_len = width.saturating_mul(height);
        if luma_len == 0 {
            return Ok(None);
        }
        let byte_array = JByteArray::from(data_obj);
        let len = env.get_array_length(&byte_array)? as usize;
        if len < luma_len {
            return Ok(None);
        }
        let mut signed = vec![0i8; luma_len];
        env.get_byte_array_region(&byte_array, 0, &mut signed)?;
        // SAFETY: `i8` and `u8` have identical layout and alignment.
        let luma = unsafe {
            let mut v = std::mem::ManuallyDrop::new(signed);
            Vec::from_raw_parts(v.as_mut_ptr() as *mut u8, v.len(), v.capacity())
        };
        Ok(Some(FrameJob {
            luma,
            width,
            height,
        }))
    })();

    match extracted {
        Ok(Some(job)) => {
            if shared.frame_tx.try_send(job).is_err() {
                shared.busy_decoding.store(false, Ordering::Release);
            }
        }
        _ => {
            shared.busy_decoding.store(false, Ordering::Release);
        }
    }
}
