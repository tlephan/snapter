//! Quitting when macOS asks for it: *Quit* in the Dock, logging out, or shutting down.
//!
//! AppKit would end the app at once then, with the last edits still in the page. So it is told to
//! wait. The page is asked to save, like when the user quits from the menu, and then macOS gets its
//! answer. AppKit asks the app's delegate, which is Tauri's and has no such method, so it gets one.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

use dispatch2::DispatchQueue;
use objc2::ffi::class_addMethod;
use objc2::runtime::{AnyClass, AnyObject, Imp, Sel};
use objc2::{sel, MainThreadMarker};
use objc2_app_kit::{NSApplication, NSApplicationTerminateReply};
use tauri::AppHandle;

use crate::tray;

/// Returns an unsigned number, and takes the object, the selector and another object.
const SIGNATURE: &std::ffi::CStr = c"Q@:@";

static APP: OnceLock<AppHandle> = OnceLock::new();
/// macOS waits for an answer.
static ASKED: AtomicBool = AtomicBool::new(false);

type ShouldTerminate =
    extern "C-unwind" fn(&AnyObject, Sel, *mut AnyObject) -> NSApplicationTerminateReply;

/// Has macOS ask from now on. For the main thread.
pub fn watch(app: &AppHandle) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let _ = APP.set(app.clone());
    let delegate = NSApplication::sharedApplication(mtm).delegate();
    let added = delegate.is_some_and(|delegate| {
        let delegate: &AnyObject = delegate.as_ref();
        add_to(delegate.class(), should_terminate)
    });
    if !added {
        log::error!("macOS may end the app before everything is saved");
    }
}

fn add_to(class: &AnyClass, method: ShouldTerminate) -> bool {
    // SAFETY: the method has the signature that is said, and AppKit calls it with that. Classes may
    // get methods at any time, and there is none of this name that it would replace.
    unsafe {
        let method = std::mem::transmute::<ShouldTerminate, Imp>(method);
        class_addMethod(
            std::ptr::from_ref(class).cast_mut(),
            sel!(applicationShouldTerminate:),
            method,
            SIGNATURE.as_ptr(),
        )
        .as_bool()
    }
}

extern "C-unwind" fn should_terminate(
    _delegate: &AnyObject,
    _method: Sel,
    _app: *mut AnyObject,
) -> NSApplicationTerminateReply {
    let Some(app) = APP.get() else {
        return NSApplicationTerminateReply::TerminateNow;
    };
    if !ASKED.swap(true, Ordering::SeqCst) {
        log::info!("macOS asks the app to quit");
        tray::request_quit(app);
    }
    // Meanwhile AppKit goes on with what comes in, also from the page.
    NSApplicationTerminateReply::TerminateLater
}

/// Gives macOS its answer: whether the app can end now. False: it didn't ask.
pub fn answer(yes: bool) -> bool {
    if !ASKED.swap(false, Ordering::SeqCst) {
        return false;
    }
    // Not through Tauri: the app ends in this call, and Tauri's event loop would still be busy with
    // the event that made it.
    DispatchQueue::main().exec_async(move || {
        if let Some(mtm) = MainThreadMarker::new() {
            NSApplication::sharedApplication(mtm).replyToApplicationShouldTerminate(yes);
        }
    });
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2::rc::Retained;
    use objc2::runtime::{ClassBuilder, NSObject};
    use objc2::{msg_send, ClassType};

    #[test]
    fn a_class_gets_the_method_and_macos_can_call_it() {
        extern "C-unwind" fn later(
            _delegate: &AnyObject,
            _method: Sel,
            _app: *mut AnyObject,
        ) -> NSApplicationTerminateReply {
            NSApplicationTerminateReply::TerminateLater
        }
        let class = ClassBuilder::new(c"SnapterTestDelegate", NSObject::class())
            .unwrap()
            .register();
        let method = sel!(applicationShouldTerminate:);
        // SAFETY: a plain object, which gets the method that is called.
        unsafe {
            let delegate: Retained<AnyObject> = msg_send![class, new];
            assert!(!class.responds_to(method));
            assert!(add_to(class, later));
            assert!(class.responds_to(method));
            let nobody = std::ptr::null_mut::<AnyObject>();
            let reply: NSApplicationTerminateReply =
                msg_send![&*delegate, applicationShouldTerminate: nobody];
            assert_eq!(reply, NSApplicationTerminateReply::TerminateLater);
        }
        assert!(!add_to(class, later), "it has it already");
    }

    #[test]
    fn there_is_no_answer_without_a_question() {
        assert!(!answer(true));
        assert!(!answer(false));
    }
}
