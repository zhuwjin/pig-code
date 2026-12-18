//! iOS photo library saver via UIKit (`UIImageWriteToSavedPhotosAlbum`).

use std::ffi::c_void;

use nsh_core::element::run_on_main_thread;
use objc2::runtime::{AnyObject, Sel};
use objc2_foundation::NSData;
use objc2_ui_kit::UIImage;

use crate::SaveImageResult;

unsafe extern "C" {
    fn UIImageWriteToSavedPhotosAlbum(
        image: *const AnyObject,
        completion_target: *const AnyObject,
        completion_selector: *const Sel,
        context_info: *mut c_void,
    );
}

pub async fn save_image(bytes: Vec<u8>, filename: &str) -> SaveImageResult {
    let name = filename.to_string();
    let res = run_on_main_thread(move || {
        let data = NSData::with_bytes(&bytes);
        let Some(image) = UIImage::imageWithData(&data) else {
            return Err("Could not decode image bytes on iOS".to_string());
        };
        let ptr: *const UIImage = &*image;
        unsafe {
            UIImageWriteToSavedPhotosAlbum(
                ptr.cast(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null_mut(),
            );
        }
        Ok(format!("Photos/{name}"))
    })
    .await;

    match res {
        Ok(Ok(path)) => SaveImageResult::ok(path),
        Ok(Err(err)) => SaveImageResult::err(err),
        Err(err) => SaveImageResult::err(format!("Main thread dispatch failed: {err}")),
    }
}
