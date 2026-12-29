use std::path::PathBuf;

/// Installs macOS `NSApplicationDelegate` handlers (`application:openURLs:` and
/// `applicationShouldHandleReopen:hasVisibleWindows:`) before `eframe`/`winit`
/// finishes launching so cold-launch and warm-launch Finder/Dock opens work.
pub fn install() {
    #[cfg(target_os = "macos")]
    imp::install();
}

/// Registers the root `egui::Context` so incoming macOS open/reopen events can
/// immediately wake the event loop.
pub fn set_egui_ctx(ctx: egui::Context) {
    #[cfg(target_os = "macos")]
    imp::set_egui_ctx(ctx);
    #[cfg(not(target_os = "macos"))]
    let _ = ctx;
}

/// Drains any file or folder paths delivered via macOS `application:openURLs:`.
pub fn take_pending_paths() -> Vec<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        imp::take_pending_paths()
    }
    #[cfg(not(target_os = "macos"))]
    {
        Vec::new()
    }
}

/// Returns `true` if macOS requested reopening the app when no windows were visible.
pub fn take_reopen_requested() -> bool {
    #[cfg(target_os = "macos")]
    {
        imp::take_reopen_requested()
    }
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use std::ffi::{c_char, c_void, CStr, OsStr};
    use std::os::unix::ffi::OsStrExt;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicPtr, Ordering};
    use std::sync::{Mutex, Once};

    type Id = *mut c_void;
    type Sel = *mut c_void;
    type Method = *mut c_void;
    type Imp = *mut c_void;

    #[cfg(target_arch = "aarch64")]
    type ObjCBool = bool;
    #[cfg(not(target_arch = "aarch64"))]
    type ObjCBool = i8;

    #[cfg(target_arch = "aarch64")]
    const OBJC_YES: ObjCBool = true;
    #[cfg(not(target_arch = "aarch64"))]
    const OBJC_YES: ObjCBool = 1;

    #[cfg(target_arch = "aarch64")]
    const REOPEN_TYPES: &CStr = c"B@:@B";
    #[cfg(not(target_arch = "aarch64"))]
    const REOPEN_TYPES: &CStr = c"c@:@c";

    #[inline]
    fn objc_bool_is_yes(v: ObjCBool) -> bool {
        #[cfg(target_arch = "aarch64")]
        {
            v
        }
        #[cfg(not(target_arch = "aarch64"))]
        {
            v != 0
        }
    }

    #[link(name = "AppKit", kind = "framework")]
    unsafe extern "C" {}

    #[link(name = "objc", kind = "dylib")]
    unsafe extern "C" {
        fn objc_getClass(name: *const c_char) -> Id;
        fn object_getClass(obj: Id) -> Id;
        fn sel_registerName(name: *const c_char) -> Sel;
        fn class_getInstanceMethod(cls: Id, name: Sel) -> Method;
        fn method_getImplementation(m: Method) -> Imp;
        fn method_setImplementation(m: Method, imp: Imp) -> Imp;
        fn class_addMethod(cls: Id, name: Sel, imp: Imp, types: *const c_char) -> ObjCBool;
        fn objc_msgSend();
        fn objc_autoreleasePoolPush() -> *mut c_void;
        fn objc_autoreleasePoolPop(pool: *mut c_void);
    }

    struct AutoReleasePool(*mut c_void);
    impl AutoReleasePool {
        unsafe fn new() -> Self {
            Self(unsafe { objc_autoreleasePoolPush() })
        }
    }
    impl Drop for AutoReleasePool {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { objc_autoreleasePoolPop(self.0) };
            }
        }
    }

    struct OpenState {
        pending_paths: Vec<PathBuf>,
        reopen_requested: bool,
        egui_ctx: Option<egui::Context>,
    }

    static STATE: Mutex<OpenState> = Mutex::new(OpenState {
        pending_paths: Vec::new(),
        reopen_requested: false,
        egui_ctx: None,
    });
    static ORIGINAL_SET_DELEGATE: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
    static INSTALL_ONCE: Once = Once::new();

    #[inline]
    unsafe fn msg0_usize(obj: Id, sel: Sel) -> usize {
        let f: unsafe extern "C" fn(Id, Sel) -> usize =
            unsafe { std::mem::transmute(objc_msgSend as *const ()) };
        unsafe { f(obj, sel) }
    }

    #[inline]
    unsafe fn msg1_usize(obj: Id, sel: Sel, arg: usize) -> Id {
        let f: unsafe extern "C" fn(Id, Sel, usize) -> Id =
            unsafe { std::mem::transmute(objc_msgSend as *const ()) };
        unsafe { f(obj, sel, arg) }
    }

    #[inline]
    unsafe fn msg0_bool(obj: Id, sel: Sel) -> ObjCBool {
        let f: unsafe extern "C" fn(Id, Sel) -> ObjCBool =
            unsafe { std::mem::transmute(objc_msgSend as *const ()) };
        unsafe { f(obj, sel) }
    }

    #[inline]
    unsafe fn msg0_cstr(obj: Id, sel: Sel) -> *const c_char {
        let f: unsafe extern "C" fn(Id, Sel) -> *const c_char =
            unsafe { std::mem::transmute(objc_msgSend as *const ()) };
        unsafe { f(obj, sel) }
    }

    fn wake_ctx(ctx: Option<egui::Context>) {
        if let Some(ctx) = ctx {
            ctx.request_repaint_of(egui::ViewportId::ROOT);
            ctx.request_repaint();
        }
    }

    fn push_paths(paths: Vec<PathBuf>) {
        if paths.is_empty() {
            return;
        }
        let ctx = {
            let mut st = STATE.lock().unwrap_or_else(|e| e.into_inner());
            st.pending_paths.extend(paths);
            st.egui_ctx.clone()
        };
        wake_ctx(ctx);
    }

    unsafe extern "C" fn application_open_urls(_this: Id, _sel: Sel, _sender: Id, urls: Id) {
        let _pool = unsafe { AutoReleasePool::new() };
        if urls.is_null() {
            return;
        }
        let count_sel = unsafe { sel_registerName(c"count".as_ptr()) };
        let object_at_sel = unsafe { sel_registerName(c"objectAtIndex:".as_ptr()) };
        let is_file_url_sel = unsafe { sel_registerName(c"isFileURL".as_ptr()) };
        let fs_rep_sel = unsafe { sel_registerName(c"fileSystemRepresentation".as_ptr()) };

        let count = unsafe { msg0_usize(urls, count_sel) };
        let mut paths = Vec::with_capacity(count);
        for i in 0..count {
            let url = unsafe { msg1_usize(urls, object_at_sel, i) };
            if url.is_null() {
                continue;
            }
            if !objc_bool_is_yes(unsafe { msg0_bool(url, is_file_url_sel) }) {
                continue;
            }
            let c_path = unsafe { msg0_cstr(url, fs_rep_sel) };
            if c_path.is_null() {
                continue;
            }
            let bytes = unsafe { CStr::from_ptr(c_path) }.to_bytes();
            if !bytes.is_empty() {
                paths.push(PathBuf::from(OsStr::from_bytes(bytes)));
            }
        }
        push_paths(paths);
    }

    unsafe extern "C" fn application_should_handle_reopen(
        _this: Id,
        _sel: Sel,
        _sender: Id,
        has_visible_windows: ObjCBool,
    ) -> ObjCBool {
        if !objc_bool_is_yes(has_visible_windows) {
            let ctx = {
                let mut st = STATE.lock().unwrap_or_else(|e| e.into_inner());
                st.reopen_requested = true;
                st.egui_ctx.clone()
            };
            wake_ctx(ctx);
        }
        OBJC_YES
    }

    unsafe fn attach_delegate_handlers(delegate: Id) {
        if delegate.is_null() {
            return;
        }
        let cls = unsafe { object_getClass(delegate) };
        if cls.is_null() {
            return;
        }

        // Adding these methods before NSApplication caches delegate flags in setDelegate:
        // ensures AppKit routes Finder/Open With/Dock document opens to us on cold launch too.
        let open_urls_sel = unsafe { sel_registerName(c"application:openURLs:".as_ptr()) };
        let open_urls_imp: Imp =
            unsafe { std::mem::transmute(application_open_urls as *const ()) };
        unsafe {
            class_addMethod(cls, open_urls_sel, open_urls_imp, c"v@:@@".as_ptr());
        }

        let reopen_sel =
            unsafe { sel_registerName(c"applicationShouldHandleReopen:hasVisibleWindows:".as_ptr()) };
        let reopen_imp: Imp =
            unsafe { std::mem::transmute(application_should_handle_reopen as *const ()) };
        unsafe {
            class_addMethod(cls, reopen_sel, reopen_imp, REOPEN_TYPES.as_ptr());
        }
    }

    unsafe extern "C" fn set_delegate_hook(this: Id, sel: Sel, delegate: Id) {
        unsafe { attach_delegate_handlers(delegate) };
        let orig_ptr = ORIGINAL_SET_DELEGATE.load(Ordering::Acquire);
        if !orig_ptr.is_null() {
            let orig: unsafe extern "C" fn(Id, Sel, Id) =
                unsafe { std::mem::transmute(orig_ptr) };
            unsafe { orig(this, sel, delegate) };
        }
    }

    pub fn install() {
        INSTALL_ONCE.call_once(|| unsafe {
            let app_cls = objc_getClass(c"NSApplication".as_ptr());
            if app_cls.is_null() {
                return;
            }
            let set_delegate_sel = sel_registerName(c"setDelegate:".as_ptr());
            let method = class_getInstanceMethod(app_cls, set_delegate_sel);
            if method.is_null() {
                return;
            }
            let orig = method_getImplementation(method);
            if orig.is_null() {
                return;
            }
            let hook_imp: Imp = std::mem::transmute(set_delegate_hook as *const ());
            if orig == hook_imp {
                return;
            }
            ORIGINAL_SET_DELEGATE.store(orig, Ordering::Release);
            method_setImplementation(method, hook_imp);
        });
    }

    pub fn set_egui_ctx(ctx: egui::Context) {
        let mut st = STATE.lock().unwrap_or_else(|e| e.into_inner());
        st.egui_ctx = Some(ctx);
    }

    pub fn take_pending_paths() -> Vec<PathBuf> {
        let mut st = STATE.lock().unwrap_or_else(|e| e.into_inner());
        std::mem::take(&mut st.pending_paths)
    }

    pub fn take_reopen_requested() -> bool {
        let mut st = STATE.lock().unwrap_or_else(|e| e.into_inner());
        std::mem::take(&mut st.reopen_requested)
    }
}
