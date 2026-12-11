//! The few things a phone does differently from a desktop: touch-sized
//! controls, text typed in a native dialog, telling the gallery about a new
//! file, and (on Android) the calls into the Java side of the app.

use std::path::Path;

/// True where the app is used by touch: no keyboard shortcuts, no window to
/// resize, text entered through the system's own dialog.
pub const TOUCH: bool = cfg!(target_os = "android");

/// Bigger controls and text for fingers.
pub fn adapt_style(ctx: &egui::Context) {
    // A popup's first frame is laid out in this size; egui's 400 px height
    // would cut the menu short in a window that has room for all of it (the
    // menu limits itself to the window).
    ctx.all_styles_mut(|style| style.spacing.default_area_size.y = 4000.0);
    if !TOUCH {
        return;
    }
    // The menu opens on touch-and-hold: half a second, as phones are used to.
    ctx.options_mut(|options| options.input_options.max_click_duration = 0.5);
    ctx.all_styles_mut(|style| {
        style.spacing.interact_size = egui::vec2(48.0, 40.0);
        style.spacing.button_padding = egui::vec2(12.0, 9.0);
        style.spacing.item_spacing = egui::vec2(10.0, 8.0);
        style.spacing.slider_width = 200.0;
        style.spacing.icon_width = 22.0;
        for font in style.text_styles.values_mut() {
            font.size *= 1.2;
        }
    });
}

/// Makes a finished recording show up in the phone's gallery.
pub fn media_scan(path: &Path) {
    #[cfg(target_os = "android")]
    android::call_void("scanFile", &[&path.to_string_lossy()]);
    #[cfg(not(target_os = "android"))]
    let _ = path;
}

#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub enum PromptState {
    Open,
    Cancelled,
    Done(String),
}

/// A text question shown by the system (Android's keyboard does not reach
/// the app's own text fields).
pub struct Prompt(#[allow(dead_code)] i32);

/// Asks for a line of text. `None` where there is no native dialog; the
/// caller then uses an ordinary text field.
pub fn prompt_text(title: &str, value: &str, password: bool) -> Option<Prompt> {
    #[cfg(target_os = "android")]
    {
        use std::sync::atomic::{AtomicI32, Ordering};
        static NEXT: AtomicI32 = AtomicI32::new(1);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        android::prompt(id, title, value, password).then_some(Prompt(id))
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = (title, value, password);
        None
    }
}

impl Prompt {
    pub fn poll(&self) -> PromptState {
        #[cfg(target_os = "android")]
        {
            // "T<text>" when confirmed, "C" when dismissed, nothing while open.
            match android::call_string("takePromptResult", self.0) {
                Some(answer) if answer.starts_with('T') => PromptState::Done(answer[1..].to_owned()),
                Some(_) => PromptState::Cancelled,
                None => PromptState::Open,
            }
        }
        #[cfg(not(target_os = "android"))]
        PromptState::Cancelled
    }
}

/// An image file being picked with the system's own picker (Android). The
/// answer is a copy in the app's folder, since the picker gives only a
/// content address the app may lose access to.
pub struct ImagePick(#[allow(dead_code)] i32);

/// Opens the system's image picker. `None` where there is none; a desktop
/// uses its file dialog instead.
pub fn pick_image() -> Option<ImagePick> {
    #[cfg(target_os = "android")]
    {
        use std::sync::atomic::{AtomicI32, Ordering};
        static NEXT: AtomicI32 = AtomicI32::new(1);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        android::call_void_int("pickImage", id).then_some(ImagePick(id))
    }
    #[cfg(not(target_os = "android"))]
    None
}

impl ImagePick {
    /// `Done` with the copied file's path.
    pub fn poll(&self) -> PromptState {
        #[cfg(target_os = "android")]
        {
            // "T<path>" when picked and copied, "C" when not, nothing while open.
            match android::call_string("takeImagePick", self.0) {
                Some(answer) if answer.starts_with('T') => PromptState::Done(answer[1..].to_owned()),
                Some(_) => PromptState::Cancelled,
                None => PromptState::Open,
            }
        }
        #[cfg(not(target_os = "android"))]
        PromptState::Cancelled
    }
}

/// The detection chime on a phone: `MainActivity.playChime(int volumePercent)`.
#[cfg(target_os = "android")]
pub fn play_chime(percent: i32) {
    android::call_void_int("playChime", percent);
}

/// Calls into `MainActivity`. Every method named here exists there with the
/// same name; a failed call is logged and reads as "nothing".
#[cfg(target_os = "android")]
pub mod android {
    use jni::objects::{JObject, JString, JValue};
    use std::sync::OnceLock;

    use jni::{JNIEnv, JavaVM};

    /// The Java VM and the activity object, as the Android glue gave them.
    static HANDLES: OnceLock<(usize, usize)> = OnceLock::new();

    /// Remembers the activity. `ndk_context` would only give the application
    /// object, which has none of `MainActivity`'s methods.
    pub fn init(app: &winit::platform::android::activity::AndroidApp) {
        let _ = HANDLES.set((app.vm_as_ptr() as usize, app.activity_as_ptr() as usize));
    }

    fn with_activity<R>(f: impl FnOnce(&mut JNIEnv, &JObject) -> jni::errors::Result<R>) -> Option<R> {
        let &(vm, activity) = HANDLES.get()?;
        // SAFETY: both come from the running activity and stay valid for
        // the life of the process' native code.
        let vm = unsafe { JavaVM::from_raw(vm as *mut _) }.ok()?;
        let mut env = vm.attach_current_thread_permanently().ok()?;
        let activity = unsafe { JObject::from_raw(activity as *mut _) };
        // A frame of its own, so the strings made here are freed on return.
        let result = env.with_local_frame(16, |env| f(env, &activity));
        match result {
            Ok(value) => Some(value),
            Err(e) => {
                let _ = env.exception_describe();
                let _ = env.exception_clear();
                log::warn!("call into the Java side failed: {e}");
                None
            }
        }
    }

    /// `void name(String...)`.
    pub fn call_void(name: &str, args: &[&str]) {
        let signature = format!("({})V", "Ljava/lang/String;".repeat(args.len()));
        with_activity(|env, activity| {
            let strings: Vec<JString> = args.iter().map(|a| env.new_string(a)).collect::<Result<_, _>>()?;
            let values: Vec<JValue> = strings.iter().map(|s| JValue::Object(s)).collect();
            env.call_method(activity, name, &signature, &values)?;
            Ok(())
        });
    }

    /// `void name(int)`; false when the call failed.
    pub fn call_void_int(name: &str, arg: i32) -> bool {
        with_activity(|env, activity| {
            env.call_method(activity, name, "(I)V", &[JValue::Int(arg)])?;
            Ok(())
        })
        .is_some()
    }

    /// `int name(String)`.
    pub fn call_int(name: &str, arg: &str) -> Option<i32> {
        with_activity(|env, activity| {
            let arg = env.new_string(arg)?;
            env.call_method(activity, name, "(Ljava/lang/String;)I", &[JValue::Object(&arg)])?.i()
        })
    }

    fn read_string(env: &mut JNIEnv, value: JObject) -> jni::errors::Result<Option<String>> {
        if value.is_null() {
            return Ok(None);
        }
        let text: String = env.get_string(&JString::from(value))?.into();
        Ok(Some(text))
    }

    /// `String name(int)`; a Java `null` is `None`.
    pub fn call_string(name: &str, arg: i32) -> Option<String> {
        with_activity(|env, activity| {
            let value = env.call_method(activity, name, "(I)Ljava/lang/String;", &[JValue::Int(arg)])?.l()?;
            read_string(env, value)
        })
        .flatten()
    }

    /// `String name()`; a Java `null` is `None`.
    pub fn call_string0(name: &str) -> Option<String> {
        with_activity(|env, activity| {
            let value = env.call_method(activity, name, "()Ljava/lang/String;", &[])?.l()?;
            read_string(env, value)
        })
        .flatten()
    }

    pub fn prompt(id: i32, title: &str, value: &str, password: bool) -> bool {
        with_activity(|env, activity| {
            let title = env.new_string(title)?;
            let value = env.new_string(value)?;
            env.call_method(
                activity,
                "promptText",
                "(ILjava/lang/String;Ljava/lang/String;Z)V",
                &[
                    JValue::Int(id),
                    JValue::Object(&title),
                    JValue::Object(&value),
                    JValue::Bool(password as u8),
                ],
            )?;
            Ok(())
        })
        .is_some()
    }
}
