//! アプリの終了。未保存の変更があるときは、ウィンドウを閉じるときと同じ確認を通す。

use std::sync::atomic::{AtomicBool, Ordering};
use tauri::{AppHandle, Manager, Runtime};

/// 未保存の変更があるか（フロントエンドが知らせる）
static HAS_UNSAVED: AtomicBool = AtomicBool::new(false);

pub fn set_unsaved(unsaved: bool) {
    HAS_UNSAVED.store(unsaved, Ordering::Relaxed);
}

/// ウィンドウを閉じる操作として終了する。確認と保存はフロントエンドの処理に任せる
pub fn request_quit<R: Runtime>(app: &AppHandle<R>) {
    let Some(window) = app.get_webview_window("main") else {
        app.exit(0);
        return;
    };
    if HAS_UNSAVED.load(Ordering::Relaxed) {
        // 確認の画面が見えるようにする
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
    if window.close().is_err() {
        app.exit(0);
    }
}

/// Dock の「終了」やログアウトなど、メニューを通らない終了にも同じ確認を通す。
/// tao のアプリケーションデリゲートには `applicationShouldTerminate:` がないため、実行時に加える
#[cfg(target_os = "macos")]
pub fn install_terminate_guard<R: Runtime>(app: &AppHandle<R>) {
    use objc2::runtime::{AnyClass, AnyObject, Imp, Sel};
    use objc2::{class, ffi, msg_send, sel};
    use std::sync::OnceLock;

    static REQUEST_QUIT: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();
    const TERMINATE_CANCEL: usize = 0;
    const TERMINATE_NOW: usize = 1;

    extern "C-unwind" fn should_terminate(_: &AnyObject, _: Sel, _: *mut AnyObject) -> usize {
        if !HAS_UNSAVED.load(Ordering::Relaxed) {
            return TERMINATE_NOW;
        }
        if let Some(request) = REQUEST_QUIT.get() {
            request();
        }
        TERMINATE_CANCEL
    }

    let handle = app.clone();
    if REQUEST_QUIT
        .set(Box::new(move || request_quit(&handle)))
        .is_err()
    {
        return;
    }
    // SAFETY: setup はメインスレッドで実行される。加えるメソッドの型は、宣言
    // `- (NSApplicationTerminateReply)applicationShouldTerminate:(NSApplication *)sender` と一致する
    unsafe {
        let ns_app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
        let delegate: *mut AnyObject = msg_send![ns_app, delegate];
        let Some(delegate_ref) = delegate.as_ref() else {
            return;
        };
        let class: *const AnyClass = delegate_ref.class();
        let imp = std::mem::transmute::<
            extern "C-unwind" fn(&AnyObject, Sel, *mut AnyObject) -> usize,
            Imp,
        >(should_terminate);
        ffi::class_addMethod(
            class.cast_mut(),
            sel!(applicationShouldTerminate:),
            imp,
            c"Q@:@".as_ptr(),
        );
    }
}
