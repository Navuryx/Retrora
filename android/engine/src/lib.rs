//! Season 1 (1.8.1) on Android.
//!
//! The Retrora app (`Season1Activity`) gives `retrora_android_start` an `ANativeWindow` from its `SurfaceView` and the
//! folder holding the downloaded paks and `heights-1.8.1.bin`, then calls the Xbox engine's C calls once per Choreographer
//! frame. Underneath it is the browser version's engine (webport), compiled natively and drawing with Vulkan (GLES
//! fallback): the real island, the bus, bots, building and the online match.
//!
//! Touch calls mirror the browser / iOS controls: move stick, look drag, and keys by browser `KeyboardEvent.code` names.
//! JNI entry points live beside the plain C API so the Java shell can call them without a hand-written `.so` glue layer.

use std::ffi::{c_char, c_void, CStr};
use std::panic::{catch_unwind, AssertUnwindSafe};

pub use retrora_engine::{retrora_engine_command, retrora_engine_frame, retrora_engine_query, retrora_engine_resize, retrora_engine_stop};

fn text(p: *const c_char) -> String {
    if p.is_null() {
        return String::new();
    }
    // SAFETY: the app passes NUL-terminated strings.
    unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
}

fn write_out(s: &str, out: *mut c_char, out_len: u32) {
    if out.is_null() || out_len == 0 {
        return;
    }
    let mut n = s.len().min(out_len as usize - 1);
    while n > 0 && !s.is_char_boundary(n) {
        n -= 1;
    }
    // SAFETY: the app gives a buffer of `out_len` bytes.
    unsafe {
        std::ptr::copy_nonoverlapping(s.as_ptr(), out as *mut u8, n);
        *out.add(n) = 0;
    }
}

/// Starts the game on `window` (an `ANativeWindow*` the app keeps alive until `retrora_engine_stop`), `width` x `height`.
/// Returns 0, or non-zero with the reason in `error`.
#[no_mangle]
pub extern "C" fn retrora_android_start(window: *mut c_void, width: u32, height: u32, build_dir: *const c_char, settings: *const c_char, error: *mut c_char, error_len: u32) -> i32 {
    let (dir, settings) = (text(build_dir), text(settings));
    let result = catch_unwind(AssertUnwindSafe(|| start_on_window(window, width, height, &dir, &settings))).unwrap_or_else(|p| {
        Err(p.downcast_ref::<String>().cloned().or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or_else(|| "the engine failed".into()))
    });
    match result {
        Ok(()) => 0,
        Err(why) => {
            write_out(&why, error, error_len);
            1
        }
    }
}

fn start_on_window(window: *mut c_void, width: u32, height: u32, dir: &str, settings: &str) -> Result<(), String> {
    if window.is_null() {
        return Err("no native window".into());
    }
    #[cfg(target_os = "android")]
    {
        use raw_window_handle::{AndroidDisplayHandle, AndroidNdkWindowHandle, RawDisplayHandle, RawWindowHandle};
        use std::ptr::NonNull;
        let handle = NonNull::new(window).ok_or_else(|| "no native window".to_string())?;
        let target = wgpu::SurfaceTargetUnsafe::RawHandle {
            raw_display_handle: Some(RawDisplayHandle::Android(AndroidDisplayHandle::new())),
            raw_window_handle: RawWindowHandle::AndroidNdk(AndroidNdkWindowHandle::new(handle)),
        };
        // SAFETY: the app keeps the ANativeWindow alive until stop.
        return unsafe { retrora_engine::start_with(target, width, height, dir, settings) };
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = window;
        Err(format!("an Android window needs an Android device ({width}x{height}, {dir}, {} bytes of settings)", settings.len()))
    }
}

fn with(f: impl FnOnce(&retrora_web::TerrainView)) {
    let _ = catch_unwind(AssertUnwindSafe(|| retrora_engine::with_view(f)));
}

#[no_mangle]
pub extern "C" fn retrora_android_stick(x: f32, y: f32) {
    with(|v| v.set_stick(x.clamp(-1.0, 1.0), y.clamp(-1.0, 1.0)));
}

#[no_mangle]
pub extern "C" fn retrora_android_look(dx: f32, dy: f32) {
    if dx.is_finite() && dy.is_finite() {
        with(|v| v.look(dx, dy));
    }
}

#[no_mangle]
pub extern "C" fn retrora_android_key(code: *const c_char, down: bool) {
    let code = text(code);
    with(|v| v.key(&code, down));
}

#[no_mangle]
pub extern "C" fn retrora_android_fire(state: i32) {
    with(|v| match state {
        1 => v.set_fire(true),
        2 => v.cancel_fire(),
        _ => v.set_fire(false),
    });
}

#[no_mangle]
pub extern "C" fn retrora_android_aim(on: bool) {
    with(|v| v.set_aim(on));
}

#[no_mangle]
pub extern "C" fn retrora_android_lift(v: f32) {
    with(|view| view.set_lift(v.clamp(-1.0, 1.0)));
}

#[cfg(target_os = "android")]
mod jni_bridge {
    use super::*;
    use jni::objects::{JClass, JFloatArray, JObject, JString};
    use jni::sys::{jboolean, jfloat, jint, jstring};
    use jni::JNIEnv;
    use ndk::native_window::NativeWindow;
    use std::cell::RefCell;
    use std::ffi::CString;

    // The engine draws into this window until stop; dropping it early would free the ANativeWindow under wgpu.
    // Kept on the UI thread (JNI start / stop / frame all run there).
    thread_local! {
        static WINDOW: RefCell<Option<NativeWindow>> = const { RefCell::new(None) };
    }

    fn jtext(env: &mut JNIEnv, value: JString) -> String {
        env.get_string(&value).map(|s| s.into()).unwrap_or_default()
    }

    fn cstring(s: String) -> CString {
        CString::new(s).unwrap_or_else(|_| CString::new("").unwrap())
    }

    #[no_mangle]
    pub extern "system" fn Java_org_retrora_app_Season1Engine_nativeStart(
        mut env: JNIEnv,
        _class: JClass,
        surface: JObject,
        width: jint,
        height: jint,
        build_dir: JString,
        settings: JString,
    ) -> jstring {
        let dir = jtext(&mut env, build_dir);
        let settings = jtext(&mut env, settings);
        let window = match unsafe { NativeWindow::from_surface(env.get_raw(), surface.as_raw()) } {
            Some(w) => w,
            None => return env.new_string("no native window from Surface").ok().map(|s| s.into_raw()).unwrap_or(std::ptr::null_mut()),
        };
        let ptr = window.ptr().as_ptr() as *mut c_void;
        let dir_c = cstring(dir);
        let settings_c = cstring(settings);
        let mut error = [0 as c_char; 512];
        let code = retrora_android_start(ptr, width.max(1) as u32, height.max(1) as u32, dir_c.as_ptr(), settings_c.as_ptr(), error.as_mut_ptr(), error.len() as u32);
        if code != 0 {
            let why = unsafe { CStr::from_ptr(error.as_ptr()) }.to_string_lossy();
            return env.new_string(why.as_ref()).ok().map(|s| s.into_raw()).unwrap_or(std::ptr::null_mut());
        }
        WINDOW.with(|slot| *slot.borrow_mut() = Some(window));
        std::ptr::null_mut()
    }

    #[no_mangle]
    pub extern "system" fn Java_org_retrora_app_Season1Engine_nativeFrame(
        env: JNIEnv,
        _class: JClass,
        dt: jfloat,
        axes: JFloatArray,
        buttons: JFloatArray,
    ) -> jint {
        let mut ax = [0.0f32; 4];
        let mut btn = [0.0f32; 17];
        let ax_ptr = if !axes.is_null() && env.get_float_array_region(&axes, 0, &mut ax).is_ok() {
            ax.as_ptr()
        } else {
            std::ptr::null()
        };
        let btn_ptr = if !buttons.is_null() && env.get_float_array_region(&buttons, 0, &mut btn).is_ok() {
            btn.as_ptr()
        } else {
            std::ptr::null()
        };
        retrora_engine_frame(dt as f64, ax_ptr, btn_ptr)
    }

    #[no_mangle]
    pub extern "system" fn Java_org_retrora_app_Season1Engine_nativeResize(_env: JNIEnv, _class: JClass, width: jint, height: jint) {
        retrora_engine_resize(width.max(1) as u32, height.max(1) as u32);
    }

    #[no_mangle]
    pub extern "system" fn Java_org_retrora_app_Season1Engine_nativeStop(_env: JNIEnv, _class: JClass) {
        retrora_engine_stop();
        WINDOW.with(|slot| *slot.borrow_mut() = None);
    }

    #[no_mangle]
    pub extern "system" fn Java_org_retrora_app_Season1Engine_nativeQuery(mut env: JNIEnv, _class: JClass, what: JString) -> jstring {
        let what = jtext(&mut env, what);
        let c = cstring(what);
        let need = retrora_engine_query(c.as_ptr(), std::ptr::null_mut(), 0);
        let mut buf = vec![0 as c_char; need as usize + 1];
        retrora_engine_query(c.as_ptr(), buf.as_mut_ptr(), buf.len() as u32);
        let text = unsafe { CStr::from_ptr(buf.as_ptr()) }.to_string_lossy();
        env.new_string(text.as_ref()).ok().map(|s| s.into_raw()).unwrap_or(std::ptr::null_mut())
    }

    #[no_mangle]
    pub extern "system" fn Java_org_retrora_app_Season1Engine_nativeCommand(mut env: JNIEnv, _class: JClass, json: JString) -> jstring {
        let json = jtext(&mut env, json);
        let c = cstring(json);
        let mut out = [0 as c_char; 512];
        let code = retrora_engine_command(c.as_ptr(), out.as_mut_ptr(), out.len() as u32);
        if code == 0 {
            return std::ptr::null_mut();
        }
        let why = unsafe { CStr::from_ptr(out.as_ptr()) }.to_string_lossy();
        env.new_string(why.as_ref()).ok().map(|s| s.into_raw()).unwrap_or(std::ptr::null_mut())
    }

    #[no_mangle]
    pub extern "system" fn Java_org_retrora_app_Season1Engine_nativeStick(_env: JNIEnv, _class: JClass, x: jfloat, y: jfloat) {
        retrora_android_stick(x, y);
    }

    #[no_mangle]
    pub extern "system" fn Java_org_retrora_app_Season1Engine_nativeLook(_env: JNIEnv, _class: JClass, dx: jfloat, dy: jfloat) {
        retrora_android_look(dx, dy);
    }

    #[no_mangle]
    pub extern "system" fn Java_org_retrora_app_Season1Engine_nativeKey(mut env: JNIEnv, _class: JClass, code: JString, down: jboolean) {
        let code = jtext(&mut env, code);
        retrora_android_key(cstring(code).as_ptr(), down != 0);
    }

    #[no_mangle]
    pub extern "system" fn Java_org_retrora_app_Season1Engine_nativeFire(_env: JNIEnv, _class: JClass, state: jint) {
        retrora_android_fire(state);
    }

    #[no_mangle]
    pub extern "system" fn Java_org_retrora_app_Season1Engine_nativeAim(_env: JNIEnv, _class: JClass, on: jboolean) {
        retrora_android_aim(on != 0);
    }

    #[no_mangle]
    pub extern "system" fn Java_org_retrora_app_Season1Engine_nativeLift(_env: JNIEnv, _class: JClass, v: jfloat) {
        retrora_android_lift(v);
    }

    #[no_mangle]
    pub extern "system" fn Java_org_retrora_app_Season1Engine_nativeLinked(_env: JNIEnv, _class: JClass) -> jboolean {
        1
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CString;

    #[test]
    fn start_without_a_window_reports_why() {
        let mut error = [0i8; 64];
        let code = retrora_android_start(std::ptr::null_mut(), 1280, 720, CString::new(".").unwrap().as_ptr(), CString::new("{}").unwrap().as_ptr(), error.as_mut_ptr(), error.len() as u32);
        assert_eq!(code, 1);
        let why = unsafe { CStr::from_ptr(error.as_ptr()) }.to_string_lossy();
        assert!(why.contains("window") || why.contains("Android"), "{why}");
    }
}
