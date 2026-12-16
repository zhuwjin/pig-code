//! Native live camera QR code scanner (`nshm`) for Pig Code Mobile.
//!
//! Exports:
//! - `<QrScannerView active={true} torch={false} onScan={({ code }) => ...} onError={({ message }) => ...} />`
//!   backed by `android.view.TextureView` + `Camera` + pure-Rust `rqrr` on Android
//!   and `AVFoundation` (`AVCaptureVideoPreviewLayer` + `AVCaptureMetadataOutput`) on iOS.
//! - `QrScanner` module (`available()`, `requestPermission()`, `decodeGrayscale()`).

pub mod decoder;

#[cfg(target_os = "android")]
mod android;
#[cfg(target_os = "ios")]
mod ios;

use nsh_core::element::{NativeEvent, native};
use nsh_core::{JsonValue, prelude::*};

/// Internal native component registry identifier.
pub const SCANNER_COMPONENT: &str = "pig-qr-scanner/view";

/// Registers the `pig-qr-scanner` TSX module and component.
#[native_module("pig-qr-scanner")]
fn native_exports(registry: &mut Registry) {
    registry
        .module::<QrScanner>()
        .register::<QrScannerView>();
}

#[cfg(target_os = "android")]
#[native_components(android)]
fn register_android_components(components: &nsh::Components) {
    android::register(components);
}

#[cfg(target_os = "ios")]
#[native_components(ios)]
fn register_ios_components(components: &nsh_platform_ios::Components) {
    ios::register(components);
}

fn platform_available() -> bool {
    #[cfg(target_os = "android")]
    {
        android::available()
    }
    #[cfg(target_os = "ios")]
    {
        ios::available()
    }
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        false
    }
}

/// Static helpers for checking camera availability, requesting camera
/// permission, and decoding grayscale QR frames directly in Rust.
#[module]
pub struct QrScanner;

#[module]
impl QrScanner {
    /// Returns `true` when the current device has a native camera scanner backend.
    pub async fn available() -> bool {
        platform_available()
    }

    /// Prompts for camera permission on Android/iOS and resolves to `true` when granted.
    pub async fn request_permission() -> bool {
        #[cfg(target_os = "android")]
        {
            android::request_permission().await
        }
        #[cfg(target_os = "ios")]
        {
            ios::request_permission().await
        }
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        {
            false
        }
    }

    /// Decode a QR code from an 8-bit row-major grayscale pixel buffer.
    pub fn decode_grayscale(pixels: Vec<u8>, width: u32, height: u32) -> Option<String> {
        decoder::decode_grayscale(&pixels, width as usize, height as usize)
    }
}

/// Props for [`QrScannerView`].
#[derive(Debug, Clone, PartialEq, Props)]
pub struct QrScannerViewProps {
    /// Whether live QR detection is active (default `true`).
    #[prop(default = true)]
    pub active: Prop<bool>,
    /// Whether the rear LED torch/flashlight is enabled (default `false`).
    #[prop(default)]
    pub torch: Prop<bool>,
}

/// Events emitted by [`QrScannerView`].
#[derive(Debug, Clone, PartialEq, Event)]
pub enum QrScannerViewEvent {
    /// Fired when a QR code is decoded from the camera feed.
    #[args(code)]
    Scan(SharedString),
    /// Fired when the camera fails to start or permission is missing.
    #[args(message)]
    Error(SharedString),
}

/// Imperative ref methods on [`QrScannerView`].
pub struct QrScannerViewApi {
    el: ElementRef,
}

#[methods]
impl QrScannerViewApi {
    /// Re-arms scanning after a previous `onScan` delivery paused detection.
    pub fn resume(&self) {
        self.el.command("resume", JsonValue::Null);
    }
}

/// Embedded native camera viewfinder that scans QR codes in real time.
#[component(methods = QrScannerViewApi)]
pub fn QrScannerView(props: QrScannerViewProps, cx: Scope<QrScannerViewEvent>) -> impl IntoElement {
    let el = element_ref();
    cx.methods(QrScannerViewApi { el });

    if !platform_available() {
        return view().hidden().into_element();
    }

    native(SCANNER_COMPONENT)
        .element_ref(&el)
        .prop("active", move || JsonValue::Bool(props.active.get()))
        .prop("torch", move || JsonValue::Bool(props.torch.get()))
        .on_native_event(move |event: &NativeEvent| match &*event.name {
            "scan" => {
                if let Some(code) = event.data.get("code").and_then(JsonValue::as_str) {
                    cx.emit(QrScannerViewEvent::Scan(SharedString::from(code.to_owned())));
                }
            }
            "error" => {
                let message = event
                    .data
                    .get("message")
                    .and_then(JsonValue::as_str)
                    .unwrap_or("camera scanner error");
                cx.emit(QrScannerViewEvent::Error(SharedString::from(
                    message.to_owned(),
                )));
            }
            _ => {}
        })
        .into_element()
}
