//! How Windows started a copy installed from its package. A packaged app
//! started at sign-in gets no arguments, so it has to ask. The question is
//! `AppInstance.GetActivatedEventArgs`, which desktop apps in a package may
//! ask from Windows 10 1809 on, the oldest the package runs on.
use std::{ffi::c_void, mem::transmute_copy, ptr::null_mut};
use windows_sys::core::{GUID, HRESULT};

type This = *mut c_void;

#[link(name = "combase.dll", kind = "raw-dylib", modifiers = "+verbatim")]
unsafe extern "system" {
    fn RoInitialize(kind: i32) -> HRESULT;
    fn RoUninitialize();
    fn RoGetActivationFactory(class: This, id: *const GUID, out: *mut This) -> HRESULT;
    fn WindowsCreateString(text: *const u16, length: u32, out: *mut This) -> HRESULT;
    fn WindowsDeleteString(text: This) -> HRESULT;
}

// From Microsoft's metadata, as the windows crate 0.61 has it.
const APP_INSTANCE_STATICS: GUID = GUID::from_u128(0x9d11e77f_9ea6_47af_a6ec_46784c5ba254);
const STARTUP_TASK: i32 = 1020;
// Where each function is in the table of its interface.
const RELEASE: usize = 2;
const GET_ACTIVATED_EVENT_ARGS: usize = 7;
const KIND: usize = 6;

/// An object of the system, let go when dropped.
struct Object(This);

impl Object {
    fn made(make: impl FnOnce(*mut This) -> HRESULT) -> Option<Self> {
        let mut out = null_mut();
        (make(&mut out) >= 0 && !out.is_null()).then_some(Self(out))
    }

    /// The function at `n` of the object's table.
    ///
    /// # Safety
    /// `F` has to be the type of that function.
    unsafe fn slot<F: Copy>(&self, n: usize) -> F {
        // SAFETY: a live object starts with a pointer to its table, and the
        // caller says what is at `n`.
        unsafe { transmute_copy(&*(*self.0.cast::<*const usize>()).add(n)) }
    }
}

impl Drop for Object {
    fn drop(&mut self) {
        type Release = unsafe extern "system" fn(This) -> u32;
        // SAFETY: every object has this function there, and is let go once.
        unsafe { self.slot::<Release>(RELEASE)(self.0) };
    }
}

fn statics() -> Option<Object> {
    let class: Vec<u16> = "Windows.ApplicationModel.AppInstance"
        .encode_utf16()
        .collect();
    let mut name = null_mut();
    // SAFETY: the text is copied, and the copy let go after its one use.
    unsafe {
        if WindowsCreateString(class.as_ptr(), class.len() as u32, &mut name) < 0 {
            return None;
        }
        let found = Object::made(|out| RoGetActivationFactory(name, &APP_INSTANCE_STATICS, out));
        WindowsDeleteString(name);
        found
    }
}

/// The kind of start, or none where Windows does not say.
fn kind() -> Option<i32> {
    type Get = unsafe extern "system" fn(This, *mut This) -> HRESULT;
    type Number = unsafe extern "system" fn(This, *mut i32) -> HRESULT;
    let statics = statics()?;
    // SAFETY: the places are those of an IAppInstanceStatics and of the
    // IActivatedEventArgs it gives.
    unsafe {
        let args =
            Object::made(|out| statics.slot::<Get>(GET_ACTIVATED_EVENT_ARGS)(statics.0, out))?;
        let mut kind = 0;
        (args.slot::<Number>(KIND)(args.0, &mut kind) >= 0).then_some(kind)
    }
}

/// Run `ask` with WinRT going on this thread, and leave the thread as it was:
/// the window sets it up in its own way later.
fn with_winrt<T>(ask: impl FnOnce() -> T) -> T {
    const MULTITHREADED: i32 = 1;
    // SAFETY: undone on the same thread, once all that `ask` made is gone.
    unsafe {
        let begun = RoInitialize(MULTITHREADED) >= 0;
        let answer = ask();
        if begun {
            RoUninitialize();
        }
        answer
    }
}

/// Whether the package's StartupTask started the app, at sign-in.
pub fn at_sign_in() -> bool {
    crate::platform::packaged() && with_winrt(kind) == Some(STARTUP_TASK)
}

#[test]
fn windows_can_be_asked_how_the_app_was_started() {
    // Only a start by the task itself gives its kind, which a test cannot
    // make. That the class is there under this identifier can be seen.
    assert!(with_winrt(|| statics().is_some()));
    // Outside a package there is no answer, and no harm in asking.
    assert_ne!(with_winrt(kind), Some(STARTUP_TASK));
    assert!(!at_sign_in());
}
