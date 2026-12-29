//! Native iOS QR code scanner component (`UIView` + Apple `AVFoundation`).
//!
//! Uses Apple's built-in `AVCaptureSession`, `AVCaptureVideoPreviewLayer`, and
//! hardware-accelerated `AVCaptureMetadataOutput` (`AVMetadataObjectTypeQRCode`)
//! with zero third-party SDK dependencies.

use std::cell::{Cell, RefCell};
use std::ptr::NonNull;
use std::rc::Rc;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use block2::RcBlock;
use dispatch2::DispatchQueue;
use nsh_core::JsonValue;
use nsh_platform_ios::{ComponentContext, Components, NativeComponent};
use objc2::rc::{Allocated, Retained};
use objc2::runtime::{AnyClass, AnyObject, Bool};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_core_foundation::CGRect;
use objc2_foundation::{NSArray, NSBundle, NSObject, NSObjectProtocol, NSString};
use objc2_ui_kit::UIView;
use tokio::sync::oneshot;

use crate::SCANNER_COMPONENT;

#[link(name = "AVFoundation", kind = "framework")]
unsafe extern "C" {}

const MEDIA_VIDEO: &str = "vide";
const AUTH_NOT_DETERMINED: isize = 0;
const AUTH_AUTHORIZED: isize = 3;
const POSITION_BACK: isize = 1;
const FOCUS_MODE_CONTINUOUS_AUTO: isize = 2;
const AUTO_FOCUS_RANGE_NEAR: isize = 1;
const DUPLICATE_COOLDOWN: Duration = Duration::from_secs(2);

/// Preferred rear camera types in descending order:
/// 1. Triple / Dual-Wide virtual multi-cameras so iOS automatically switches to
///    the ultrawide macro lens when scanning a computer screen up close.
/// 2. Dual / Wide-Angle fallbacks for older iPhones and iPads.
const BACK_CAMERA_TYPES: &[&str] = &[
    "AVCaptureDeviceTypeBuiltInTripleCamera",
    "AVCaptureDeviceTypeBuiltInDualWideCamera",
    "AVCaptureDeviceTypeBuiltInDualCamera",
    "AVCaptureDeviceTypeBuiltInWideAngleCamera",
];

fn select_best_back_camera(device_cls: &AnyClass) -> Option<Retained<AnyObject>> {
    let media = NSString::from_str(MEDIA_VIDEO);
    for device_type in BACK_CAMERA_TYPES {
        let dt = NSString::from_str(device_type);
        let device: Option<Retained<AnyObject>> = unsafe {
            msg_send![
                device_cls,
                defaultDeviceWithDeviceType: &*dt,
                mediaType: &*media,
                position: POSITION_BACK
            ]
        };
        if device.is_some() {
            return device;
        }
    }
    unsafe { msg_send![device_cls, defaultDeviceWithMediaType: &*media] }
}

fn configure_camera_focus(device: &AnyObject) {
    unsafe {
        let mut err: *mut AnyObject = std::ptr::null_mut();
        let locked: Bool = msg_send![device, lockForConfiguration: &mut err];
        if !locked.as_bool() {
            return;
        }
        let supports_continuous: Bool =
            msg_send![device, isFocusModeSupported: FOCUS_MODE_CONTINUOUS_AUTO];
        if supports_continuous.as_bool() {
            let _: () = msg_send![device, setFocusMode: FOCUS_MODE_CONTINUOUS_AUTO];
        }
        let supports_range: Bool = msg_send![device, isAutoFocusRangeRestrictionSupported];
        if supports_range.as_bool() {
            let _: () = msg_send![device, setAutoFocusRangeRestriction: AUTO_FOCUS_RANGE_NEAR];
        }
        let _: () = msg_send![device, setSubjectAreaChangeMonitoringEnabled: Bool::YES];

        // On triple / dual-wide virtual cameras, 1.0x is the ultrawide lens and the
        // first switch-over factor (typically 2.0) is the natural 1x wide lens while
        // keeping automatic close-range macro switching active.
        let switch_overs: Option<Retained<NSArray<AnyObject>>> =
            msg_send![device, virtualDeviceSwitchOverVideoFactors];
        if let Some(factors) = switch_overs
            && factors.count() > 0
        {
            let first = factors.objectAtIndex(0);
            let natural_1x: f64 = msg_send![&*first, doubleValue];
            let min_zoom: f64 = msg_send![device, minAvailableVideoZoomFactor];
            let max_zoom: f64 = msg_send![device, maxAvailableVideoZoomFactor];
            if natural_1x >= min_zoom && natural_1x <= max_zoom && natural_1x > 1.0 {
                let _: () = msg_send![device, setVideoZoomFactor: natural_1x];
            }
        }
        let _: () = msg_send![device, unlockForConfiguration];
    }
}

pub fn available() -> bool {
    let Some(cls) = AnyClass::get(c"AVCaptureDevice") else {
        return false;
    };
    select_best_back_camera(cls).is_some()
}

pub async fn request_permission() -> bool {
    let Some(cls) = AnyClass::get(c"AVCaptureDevice") else {
        return false;
    };
    // Guard against iOS aborting when NSCameraUsageDescription is missing.
    let key = NSString::from_str("NSCameraUsageDescription");
    let info = NSBundle::mainBundle().objectForInfoDictionaryKey(&key);
    if info.is_none() {
        return false;
    }

    let media = NSString::from_str(MEDIA_VIDEO);
    let status: isize = unsafe { msg_send![cls, authorizationStatusForMediaType: &*media] };
    if status == AUTH_AUTHORIZED {
        return true;
    }
    if status != AUTH_NOT_DETERMINED {
        return false;
    }

    let (tx, rx) = oneshot::channel::<bool>();
    let tx = Mutex::new(Some(tx));
    let block = RcBlock::new(move |granted: Bool| {
        if let Some(sender) = tx.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = sender.send(granted.as_bool());
        }
    });
    unsafe {
        let _: () = msg_send![cls, requestAccessForMediaType: &*media, completionHandler: &*block];
    }
    rx.await.unwrap_or(false)
}

pub fn register(components: &Components) {
    components.register(
        SCANNER_COMPONENT,
        Rc::new(|context: ComponentContext| -> Box<dyn NativeComponent> {
            let mtm = MainThreadMarker::new().expect("iOS components run on main thread");
            Box::new(IosQrScanner::new(context, mtm))
        }),
    );
}

struct PreviewViewIvars {
    preview_layer: RefCell<Option<Retained<AnyObject>>>,
}

define_class!(
    #[unsafe(super(UIView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = PreviewViewIvars]
    struct PigQrPreviewView;

    impl PigQrPreviewView {
        #[unsafe(method(layoutSubviews))]
        fn layout_subviews(&self) {
            let _: () = unsafe { msg_send![super(self), layoutSubviews] };
            if let Some(layer) = self.ivars().preview_layer.borrow().as_ref() {
                let bounds: CGRect = self.bounds();
                let _: () = unsafe { msg_send![&**layer, setFrame: bounds] };
            }
        }
    }
);

impl PigQrPreviewView {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this: Allocated<Self> = mtm.alloc();
        let this = this.set_ivars(PreviewViewIvars {
            preview_layer: RefCell::new(None),
        });
        unsafe { msg_send![super(this), initWithFrame: CGRect::ZERO] }
    }

    fn attach_preview_layer(&self, layer: Retained<AnyObject>) {
        let bounds: CGRect = self.bounds();
        unsafe {
            let _: () = msg_send![&*layer, setFrame: bounds];
            let host_layer: Retained<AnyObject> = msg_send![self, layer];
            let _: () = msg_send![&*host_layer, addSublayer: &*layer];
        }
        *self.ivars().preview_layer.borrow_mut() = Some(layer);
    }
}

struct DelegateIvars {
    context: ComponentContext,
    active: Rc<Cell<bool>>,
    paused: Rc<Cell<bool>>,
    last_code: RefCell<Option<(String, Instant)>>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = DelegateIvars]
    struct PigQrMetadataDelegate;

    unsafe impl NSObjectProtocol for PigQrMetadataDelegate {}

    impl PigQrMetadataDelegate {
        #[unsafe(method(captureOutput:didOutputMetadataObjects:fromConnection:))]
        fn did_output_metadata_objects(
            &self,
            _output: &AnyObject,
            objects: &NSArray<AnyObject>,
            _connection: &AnyObject,
        ) {
            if !self.ivars().active.get() || self.ivars().paused.get() {
                return;
            }
            let count = objects.count();
            for i in 0..count {
                let obj = objects.objectAtIndex(i);
                let value: Option<Retained<NSString>> = unsafe { msg_send![&*obj, stringValue] };
                if let Some(ns_str) = value {
                    let code = ns_str.to_string();
                    let trimmed = code.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    let now = Instant::now();
                    let mut last = self.ivars().last_code.borrow_mut();
                    let is_dup = last.as_ref().is_some_and(|(prev, at)| {
                        prev == trimmed && now.duration_since(*at) < DUPLICATE_COOLDOWN
                    });
                    if is_dup {
                        continue;
                    }
                    *last = Some((trimmed.to_owned(), now));
                    self.ivars().paused.set(true);
                    self.ivars()
                        .context
                        .emit("scan", serde_json::json!({ "code": trimmed }));
                    break;
                }
            }
        }
    }
);

impl PigQrMetadataDelegate {
    fn new(
        mtm: MainThreadMarker,
        context: ComponentContext,
        active: Rc<Cell<bool>>,
        paused: Rc<Cell<bool>>,
    ) -> Retained<Self> {
        let this: Allocated<Self> = mtm.alloc();
        let this = this.set_ivars(DelegateIvars {
            context,
            active,
            paused,
            last_code: RefCell::new(None),
        });
        unsafe { msg_send![super(this), init] }
    }
}

struct IosQrScanner {
    view: Retained<PigQrPreviewView>,
    session: Option<Retained<AnyObject>>,
    device: Option<Retained<AnyObject>>,
    _delegate: Option<Retained<PigQrMetadataDelegate>>,
    active: Rc<Cell<bool>>,
    paused: Rc<Cell<bool>>,
}

impl IosQrScanner {
    fn new(context: ComponentContext, mtm: MainThreadMarker) -> Self {
        let view = PigQrPreviewView::new(mtm);
        let active = Rc::new(Cell::new(true));
        let paused = Rc::new(Cell::new(false));
        let mut scanner = Self {
            view,
            session: None,
            device: None,
            _delegate: None,
            active,
            paused,
        };
        if let Err(message) = scanner.setup_session(&context, mtm) {
            log::warn!("pig-qr-scanner: iOS AVFoundation init failed: {message}");
            context.emit("error", serde_json::json!({ "message": message }));
        }
        scanner
    }

    fn setup_session(&mut self, context: &ComponentContext, mtm: MainThreadMarker) -> Result<(), String> {
        let device_cls = AnyClass::get(c"AVCaptureDevice").ok_or("AVCaptureDevice unavailable")?;
        let session_cls = AnyClass::get(c"AVCaptureSession").ok_or("AVCaptureSession unavailable")?;
        let input_cls =
            AnyClass::get(c"AVCaptureDeviceInput").ok_or("AVCaptureDeviceInput unavailable")?;
        let output_cls = AnyClass::get(c"AVCaptureMetadataOutput")
            .ok_or("AVCaptureMetadataOutput unavailable")?;
        let layer_cls = AnyClass::get(c"AVCaptureVideoPreviewLayer")
            .ok_or("AVCaptureVideoPreviewLayer unavailable")?;

        let device = select_best_back_camera(device_cls).ok_or("no camera device available")?;
        configure_camera_focus(&device);

        let mut err: *mut AnyObject = std::ptr::null_mut();
        let input: Option<Retained<AnyObject>> =
            unsafe { msg_send![input_cls, deviceInputWithDevice: &*device, error: &mut err] };
        let input = input.ok_or("failed to create AVCaptureDeviceInput")?;

        let session: Retained<AnyObject> = unsafe { msg_send![session_cls, new] };
        let can_add_input: Bool = unsafe { msg_send![&*session, canAddInput: &*input] };
        if !can_add_input.as_bool() {
            return Err("AVCaptureSession cannot add camera input".to_owned());
        }
        unsafe {
            let _: () = msg_send![&*session, addInput: &*input];
        }

        let output: Retained<AnyObject> = unsafe { msg_send![output_cls, new] };
        let can_add_output: Bool = unsafe { msg_send![&*session, canAddOutput: &*output] };
        if !can_add_output.as_bool() {
            return Err("AVCaptureSession cannot add metadata output".to_owned());
        }
        unsafe {
            let _: () = msg_send![&*session, addOutput: &*output];
        }

        let delegate = PigQrMetadataDelegate::new(
            mtm,
            context.clone(),
            Rc::clone(&self.active),
            Rc::clone(&self.paused),
        );
        let main_queue = DispatchQueue::main();
        let queue_ptr = NonNull::from(main_queue).as_ptr().cast::<AnyObject>();
        unsafe {
            let _: () = msg_send![&*output, setMetadataObjectsDelegate: &*delegate, queue: queue_ptr];
            let qr_type = NSString::from_str("org.iso.QRCode");
            let types = NSArray::from_slice(&[&*qr_type]);
            let _: () = msg_send![&*output, setMetadataObjectTypes: &*types];
        }

        let preview_layer: Retained<AnyObject> =
            unsafe { msg_send![layer_cls, layerWithSession: &*session] };
        let gravity = NSString::from_str("AVLayerVideoGravityResizeAspectFill");
        unsafe {
            let _: () = msg_send![&*preview_layer, setVideoGravity: &*gravity];
        }
        self.view.attach_preview_layer(preview_layer);

        unsafe {
            let _: () = msg_send![&*session, startRunning];
        }
        self.session = Some(session);
        self.device = Some(device);
        self._delegate = Some(delegate);
        Ok(())
    }

    fn set_torch(&self, on: bool) {
        let Some(device) = self.device.as_ref() else {
            return;
        };
        unsafe {
            let has_torch: Bool = msg_send![&**device, hasTorch];
            if !has_torch.as_bool() {
                return;
            }
            let mut err: *mut AnyObject = std::ptr::null_mut();
            let locked: Bool = msg_send![&**device, lockForConfiguration: &mut err];
            if locked.as_bool() {
                let mode: isize = if on { 1 } else { 0 };
                let _: () = msg_send![&**device, setTorchMode: mode];
                let _: () = msg_send![&**device, unlockForConfiguration];
            }
        }
    }
}

impl Drop for IosQrScanner {
    fn drop(&mut self) {
        self.set_torch(false);
        if let Some(session) = self.session.take() {
            unsafe {
                let _: () = msg_send![&*session, stopRunning];
            }
        }
    }
}

impl NativeComponent for IosQrScanner {
    fn view(&self) -> &UIView {
        &self.view
    }

    fn set_prop(&mut self, name: &str, value: Option<&JsonValue>) {
        match name {
            "active" => {
                let active = value.and_then(JsonValue::as_bool).unwrap_or(true);
                self.active.set(active);
                if active {
                    self.paused.set(false);
                }
            }
            "torch" => {
                let on = value.and_then(JsonValue::as_bool).unwrap_or(false);
                self.set_torch(on);
            }
            _ => {}
        }
    }

    fn command(&mut self, name: &str, _args: &JsonValue) {
        if name == "resume" {
            self.paused.set(false);
        }
    }
}
