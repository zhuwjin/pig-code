//! Android gallery saver via `MediaStore.Images.Media` over JNI.
//!
//! Uses `IS_PENDING` + `RELATIVE_PATH = "Pictures/PigCode"` on Android 10+ (API 29+)
//! so images appear immediately in the system Gallery with zero runtime permissions.

use std::mem::ManuallyDrop;

use nsh_platform_android as nsh;
use nsh::jni::JNIEnv;
use nsh::jni::objects::{JObject, JValue};

use crate::SaveImageResult;

pub fn save_image(bytes: Vec<u8>, mime_type: &str, filename: &str) -> SaveImageResult {
    let raw_ctx = ndk_context::android_context().context();
    if raw_ctx.is_null() {
        return SaveImageResult::err("Android context is unavailable");
    }

    let result = nsh::with_env(|env| save_with_env(env, raw_ctx, &bytes, mime_type, filename));
    match result {
        Ok(Ok(path)) => SaveImageResult::ok(path),
        Ok(Err(err)) => SaveImageResult::err(err),
        Err(err) => SaveImageResult::err(format!("JNI bridge error: {err}")),
    }
}

fn save_with_env(
    env: &mut JNIEnv<'_>,
    raw_ctx: *mut std::ffi::c_void,
    bytes: &[u8],
    mime_type: &str,
    filename: &str,
) -> Result<Result<String, String>, nsh::jni::errors::Error> {
    let ctx = ManuallyDrop::new(unsafe { JObject::from_raw(raw_ctx.cast()) });

    let sdk_int = env
        .get_static_field("android/os/Build$VERSION", "SDK_INT", "I")?
        .i()?;

    let resolver = env
        .call_method(
            &*ctx,
            "getContentResolver",
            "()Landroid/content/ContentResolver;",
            &[],
        )?
        .l()?;
    if resolver.is_null() {
        return Ok(Err("Android ContentResolver is null".to_string()));
    }

    let values = env.new_object("android/content/ContentValues", "()V", &[])?;
    put_string(env, &values, "_display_name", filename)?;
    put_string(env, &values, "mime_type", mime_type)?;
    if sdk_int >= 29 {
        put_string(env, &values, "relative_path", "Pictures/PigCode")?;
        put_int(env, &values, "is_pending", 1)?;
    }

    let collection = env
        .get_static_field(
            "android/provider/MediaStore$Images$Media",
            "EXTERNAL_CONTENT_URI",
            "Landroid/net/Uri;",
        )?
        .l()?;
    if collection.is_null() {
        return Ok(Err("MediaStore EXTERNAL_CONTENT_URI is null".to_string()));
    }

    let inserted_uri = env
        .call_method(
            &resolver,
            "insert",
            "(Landroid/net/Uri;Landroid/content/ContentValues;)Landroid/net/Uri;",
            &[JValue::Object(&collection), JValue::Object(&values)],
        )?
        .l()?;
    if inserted_uri.is_null() {
        clear_exception(env);
        return Ok(Err("MediaStore refused to create image entry".to_string()));
    }

    let write_res = (|| -> Result<(), String> {
        let out = env
            .call_method(
                &resolver,
                "openOutputStream",
                "(Landroid/net/Uri;)Ljava/io/OutputStream;",
                &[JValue::Object(&inserted_uri)],
            )
            .and_then(|v| v.l())
            .map_err(|e| format!("openOutputStream failed: {e}"))?;
        if out.is_null() {
            return Err("MediaStore returned a null OutputStream".to_string());
        }

        let jbytes = env
            .byte_array_from_slice(bytes)
            .map_err(|e| format!("byte_array_from_slice failed: {e}"))?;
        let write_err = env
            .call_method(&out, "write", "([B)V", &[JValue::Object(&jbytes)])
            .and_then(|_| env.call_method(&out, "flush", "()V", &[]))
            .err()
            .map(|e| format!("OutputStream write failed: {e}"));
        let _ = env.call_method(&out, "close", "()V", &[]);
        if let Some(err) = write_err {
            return Err(err);
        }
        Ok(())
    })();

    if let Err(err) = write_res {
        clear_exception(env);
        let _ = env.call_method(
            &resolver,
            "delete",
            "(Landroid/net/Uri;Ljava/lang/String;[Ljava/lang/String;)I",
            &[
                JValue::Object(&inserted_uri),
                JValue::Object(&JObject::null()),
                JValue::Object(&JObject::null()),
            ],
        );
        return Ok(Err(err));
    }

    if sdk_int >= 29 {
        let done = env.new_object("android/content/ContentValues", "()V", &[])?;
        put_int(env, &done, "is_pending", 0)?;
        let _ = env.call_method(
            &resolver,
            "update",
            "(Landroid/net/Uri;Landroid/content/ContentValues;Ljava/lang/String;[Ljava/lang/String;)I",
            &[
                JValue::Object(&inserted_uri),
                JValue::Object(&done),
                JValue::Object(&JObject::null()),
                JValue::Object(&JObject::null()),
            ],
        );
    }

    Ok(Ok(format!("Pictures/PigCode/{filename}")))
}

fn put_string(
    env: &mut JNIEnv<'_>,
    values: &JObject<'_>,
    key: &str,
    val: &str,
) -> Result<(), nsh::jni::errors::Error> {
    let k = env.new_string(key)?;
    let v = env.new_string(val)?;
    env.call_method(
        values,
        "put",
        "(Ljava/lang/String;Ljava/lang/String;)V",
        &[JValue::Object(&k), JValue::Object(&v)],
    )?;
    Ok(())
}

fn put_int(
    env: &mut JNIEnv<'_>,
    values: &JObject<'_>,
    key: &str,
    val: i32,
) -> Result<(), nsh::jni::errors::Error> {
    let k = env.new_string(key)?;
    let boxed = env
        .call_static_method(
            "java/lang/Integer",
            "valueOf",
            "(I)Ljava/lang/Integer;",
            &[JValue::Int(val)],
        )?
        .l()?;
    env.call_method(
        values,
        "put",
        "(Ljava/lang/String;Ljava/lang/Integer;)V",
        &[JValue::Object(&k), JValue::Object(&boxed)],
    )?;
    Ok(())
}

fn clear_exception(env: &mut JNIEnv<'_>) {
    if matches!(env.exception_check(), Ok(true)) {
        let _ = env.exception_clear();
    }
}
