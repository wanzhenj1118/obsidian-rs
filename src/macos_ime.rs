/// Installs macOS `NSTextInputClient` and `NSTextInputContext` hooks so that:
/// 1. `WinitView`'s `selectedRange` returns a valid insertion range (instead of
///    `winit`'s hardcoded `{NSNotFound, 0}`) whenever an editor or text field is active,
///    enabling macOS's native input-source / Caps Lock / Dictation cursor indicator pill.
/// 2. `firstRectForCharacterRange:actualRange:` populates `*actual_range` consistently.
/// 3. Input-source change notifications (`NSTextInputContextKeyboardSelectionDidChangeNotification`)
///    immediately call `invalidateCharacterCoordinates` (and `textInputClientDidUpdateSelection`
///    on macOS 15.4+) so the indicator anchors cleanly under the active caret.
pub fn install() {
    #[cfg(target_os = "macos")]
    imp::install();
}

/// Registers the root `egui::Context` so input-source change events can wake the UI.
pub fn set_egui_ctx(ctx: egui::Context) {
    #[cfg(target_os = "macos")]
    imp::set_egui_ctx(ctx);
    #[cfg(not(target_os = "macos"))]
    let _ = ctx;
}

/// Syncs the active viewport's IME cursor rect from `egui::PlatformOutput::ime`.
pub fn sync_ime_rect(cursor_rect: Option<egui::Rect>) {
    #[cfg(target_os = "macos")]
    imp::sync_ime_rect(cursor_rect);
    #[cfg(not(target_os = "macos"))]
    let _ = cursor_rect;
}

#[cfg(target_os = "macos")]
mod imp {
    use std::ffi::{c_char, c_void};
    use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU64, Ordering};
    use std::sync::{Mutex, Once};

    type Id = *mut c_void;
    type Sel = *mut c_void;
    type Method = *mut c_void;
    type Imp = *mut c_void;

    #[cfg(target_arch = "aarch64")]
    type ObjCBool = bool;
    #[cfg(not(target_arch = "aarch64"))]
    type ObjCBool = i8;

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

    const NS_NOT_FOUND: usize = isize::MAX as usize;

    #[repr(C)]
    #[derive(Copy, Clone)]
    struct NSRange {
        location: usize,
        length: usize,
    }

    #[repr(C)]
    #[derive(Copy, Clone)]
    struct NSPoint {
        x: f64,
        y: f64,
    }

    #[repr(C)]
    #[derive(Copy, Clone)]
    struct NSSize {
        width: f64,
        height: f64,
    }

    #[repr(C)]
    #[derive(Copy, Clone)]
    struct NSRect {
        origin: NSPoint,
        size: NSSize,
    }

    #[link(name = "AppKit", kind = "framework")]
    unsafe extern "C" {
        static NSTextInputContextKeyboardSelectionDidChangeNotification: Id;
    }

    #[link(name = "objc", kind = "dylib")]
    unsafe extern "C" {
        fn objc_getClass(name: *const c_char) -> Id;
        fn object_getClass(obj: Id) -> Id;
        fn objc_allocateClassPair(superclass: Id, name: *const c_char, extra_bytes: usize) -> Id;
        fn objc_registerClassPair(cls: Id);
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

    static EGUI_CTX: Mutex<Option<egui::Context>> = Mutex::new(None);
    static IME_ACTIVE: AtomicBool = AtomicBool::new(false);
    static HOOKED_VIEW: AtomicBool = AtomicBool::new(false);
    static LAST_RECT_KEY: AtomicU64 = AtomicU64::new(0);
    static ORIGINAL_SELECTED_RANGE: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
    static ORIGINAL_FIRST_RECT: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
    static INSTALL_ONCE: Once = Once::new();
    static OBSERVER_ONCE: Once = Once::new();

    #[inline]
    unsafe fn msg0_id(obj: Id, sel: Sel) -> Id {
        let f: unsafe extern "C" fn(Id, Sel) -> Id =
            unsafe { std::mem::transmute(objc_msgSend as *const ()) };
        unsafe { f(obj, sel) }
    }

    #[inline]
    unsafe fn msg0_void(obj: Id, sel: Sel) {
        let f: unsafe extern "C" fn(Id, Sel) =
            unsafe { std::mem::transmute(objc_msgSend as *const ()) };
        unsafe { f(obj, sel) }
    }

    #[inline]
    unsafe fn msg0_bool(obj: Id, sel: Sel) -> bool {
        let f: unsafe extern "C" fn(Id, Sel) -> ObjCBool =
            unsafe { std::mem::transmute(objc_msgSend as *const ()) };
        objc_bool_is_yes(unsafe { f(obj, sel) })
    }

    #[inline]
    unsafe fn msg1_sel_bool(obj: Id, sel: Sel, arg: Sel) -> bool {
        let f: unsafe extern "C" fn(Id, Sel, Sel) -> ObjCBool =
            unsafe { std::mem::transmute(objc_msgSend as *const ()) };
        objc_bool_is_yes(unsafe { f(obj, sel, arg) })
    }

    #[inline]
    unsafe fn msg0_range(obj: Id, sel: Sel) -> NSRange {
        let f: unsafe extern "C" fn(Id, Sel) -> NSRange =
            unsafe { std::mem::transmute(objc_msgSend as *const ()) };
        unsafe { f(obj, sel) }
    }

    #[inline]
    unsafe fn msg4_add_observer(
        center: Id,
        sel: Sel,
        observer: Id,
        callback_sel: Sel,
        name: Id,
        object: Id,
    ) {
        let f: unsafe extern "C" fn(Id, Sel, Id, Sel, Id, Id) =
            unsafe { std::mem::transmute(objc_msgSend as *const ()) };
        unsafe { f(center, sel, observer, callback_sel, name, object) };
    }

    unsafe fn is_main_thread() -> bool {
        let cls = unsafe { objc_getClass(c"NSThread".as_ptr()) };
        if cls.is_null() {
            return false;
        }
        let sel = unsafe { sel_registerName(c"isMainThread".as_ptr()) };
        unsafe { msg0_bool(cls, sel) }
    }

    unsafe fn key_window_first_responder() -> Id {
        let app_cls = unsafe { objc_getClass(c"NSApplication".as_ptr()) };
        if app_cls.is_null() {
            return std::ptr::null_mut();
        }
        let shared_app = unsafe { msg0_id(app_cls, sel_registerName(c"sharedApplication".as_ptr())) };
        if shared_app.is_null() {
            return std::ptr::null_mut();
        }
        let window = unsafe { msg0_id(shared_app, sel_registerName(c"keyWindow".as_ptr())) };
        if window.is_null() {
            return std::ptr::null_mut();
        }
        unsafe { msg0_id(window, sel_registerName(c"firstResponder".as_ptr())) }
    }

    unsafe fn effective_selected_range(view: Id) -> NSRange {
        let marked_sel = unsafe { sel_registerName(c"markedRange".as_ptr()) };
        let responds_sel = unsafe { sel_registerName(c"respondsToSelector:".as_ptr()) };
        if unsafe { msg1_sel_bool(view, responds_sel, marked_sel) } {
            let marked = unsafe { msg0_range(view, marked_sel) };
            if marked.location != NS_NOT_FOUND && marked.length > 0 {
                return NSRange {
                    location: marked.length,
                    length: 0,
                };
            }
        }
        NSRange {
            location: 0,
            length: 0,
        }
    }

    unsafe extern "C" fn selected_range_hook(this: Id, sel: Sel) -> NSRange {
        if IME_ACTIVE.load(Ordering::Acquire) && !this.is_null() {
            return unsafe { effective_selected_range(this) };
        }
        let orig_ptr = ORIGINAL_SELECTED_RANGE.load(Ordering::Acquire);
        if !orig_ptr.is_null() {
            let orig: unsafe extern "C" fn(Id, Sel) -> NSRange =
                unsafe { std::mem::transmute(orig_ptr) };
            return unsafe { orig(this, sel) };
        }
        NSRange {
            location: NS_NOT_FOUND,
            length: 0,
        }
    }

    unsafe extern "C" fn first_rect_hook(
        this: Id,
        sel: Sel,
        range: NSRange,
        actual_range: *mut NSRange,
    ) -> NSRect {
        if IME_ACTIVE.load(Ordering::Acquire) && !this.is_null() && !actual_range.is_null() {
            unsafe {
                *actual_range = effective_selected_range(this);
            }
        }
        let orig_ptr = ORIGINAL_FIRST_RECT.load(Ordering::Acquire);
        if !orig_ptr.is_null() {
            let orig: unsafe extern "C" fn(Id, Sel, NSRange, *mut NSRange) -> NSRect =
                unsafe { std::mem::transmute(orig_ptr) };
            return unsafe { orig(this, sel, range, actual_range) };
        }
        NSRect {
            origin: NSPoint { x: 0.0, y: 0.0 },
            size: NSSize {
                width: 0.0,
                height: 0.0,
            },
        }
    }

    unsafe fn hook_view_class(cls: Id) {
        if cls.is_null() || HOOKED_VIEW.load(Ordering::Acquire) {
            return;
        }
        unsafe {
            let sel_selected = sel_registerName(c"selectedRange".as_ptr());
            let sel_first_rect =
                sel_registerName(c"firstRectForCharacterRange:actualRange:".as_ptr());
            let sel_marked = sel_registerName(c"markedRange".as_ptr());

            let m_selected = class_getInstanceMethod(cls, sel_selected);
            let m_first_rect = class_getInstanceMethod(cls, sel_first_rect);
            let m_marked = class_getInstanceMethod(cls, sel_marked);
            if m_selected.is_null() || m_first_rect.is_null() || m_marked.is_null() {
                return;
            }

            if HOOKED_VIEW
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_err()
            {
                return;
            }

            let orig_sel_imp = method_getImplementation(m_selected);
            let hook_sel_imp: Imp = std::mem::transmute(selected_range_hook as *const ());
            if !orig_sel_imp.is_null() && orig_sel_imp != hook_sel_imp {
                ORIGINAL_SELECTED_RANGE.store(orig_sel_imp, Ordering::Release);
                method_setImplementation(m_selected, hook_sel_imp);
            }

            let orig_rect_imp = method_getImplementation(m_first_rect);
            let hook_rect_imp: Imp = std::mem::transmute(first_rect_hook as *const ());
            if !orig_rect_imp.is_null() && orig_rect_imp != hook_rect_imp {
                ORIGINAL_FIRST_RECT.store(orig_rect_imp, Ordering::Release);
                method_setImplementation(m_first_rect, hook_rect_imp);
            }
        }
    }

    unsafe fn ensure_view_hooked() {
        if HOOKED_VIEW.load(Ordering::Acquire) {
            return;
        }
        let winit_cls = unsafe { objc_getClass(c"WinitView".as_ptr()) };
        if !winit_cls.is_null() {
            unsafe { hook_view_class(winit_cls) };
            return;
        }
        let fr = unsafe { key_window_first_responder() };
        if !fr.is_null() {
            let cls = unsafe { object_getClass(fr) };
            unsafe { hook_view_class(cls) };
        }
    }

    unsafe fn notify_input_context(invalidate_coords: bool) {
        if !unsafe { is_main_thread() } {
            return;
        }
        let _pool = unsafe { AutoReleasePool::new() };
        let fr = unsafe { key_window_first_responder() };
        if fr.is_null() {
            return;
        }
        let responds_sel = unsafe { sel_registerName(c"respondsToSelector:".as_ptr()) };
        let input_ctx_sel = unsafe { sel_registerName(c"inputContext".as_ptr()) };
        if !unsafe { msg1_sel_bool(fr, responds_sel, input_ctx_sel) } {
            return;
        }
        let input_ctx = unsafe { msg0_id(fr, input_ctx_sel) };
        if input_ctx.is_null() {
            return;
        }
        if invalidate_coords {
            let inv_sel = unsafe { sel_registerName(c"invalidateCharacterCoordinates".as_ptr()) };
            if unsafe { msg1_sel_bool(input_ctx, responds_sel, inv_sel) } {
                unsafe { msg0_void(input_ctx, inv_sel) };
            }
        }
        // Available on macOS 15.4+: prompts TextInputUI/CursorUI to refresh selection anchors.
        let sel_upd = unsafe { sel_registerName(c"textInputClientDidUpdateSelection".as_ptr()) };
        if unsafe { msg1_sel_bool(input_ctx, responds_sel, sel_upd) } {
            unsafe { msg0_void(input_ctx, sel_upd) };
        }
    }

    unsafe extern "C" fn handle_input_source_changed(_this: Id, _sel: Sel, _notif: Id) {
        if IME_ACTIVE.load(Ordering::Acquire) {
            unsafe { notify_input_context(true) };
        }
        let ctx = EGUI_CTX.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some(ctx) = ctx {
            ctx.request_repaint();
        }
    }

    unsafe fn register_input_source_observer() {
        OBSERVER_ONCE.call_once(|| unsafe {
            let _pool = AutoReleasePool::new();
            let ns_object = objc_getClass(c"NSObject".as_ptr());
            let nc_cls = objc_getClass(c"NSNotificationCenter".as_ptr());
            if ns_object.is_null() || nc_cls.is_null() {
                return;
            }
            let obs_cls = objc_allocateClassPair(ns_object, c"ObsidianRsImeObserver".as_ptr(), 0);
            if obs_cls.is_null() {
                return;
            }
            let cb_sel = sel_registerName(c"handleInputSourceChanged:".as_ptr());
            let cb_imp: Imp = std::mem::transmute(handle_input_source_changed as *const ());
            class_addMethod(obs_cls, cb_sel, cb_imp, c"v@:@".as_ptr());
            objc_registerClassPair(obs_cls);

            let alloc = msg0_id(obs_cls, sel_registerName(c"alloc".as_ptr()));
            if alloc.is_null() {
                return;
            }
            let observer = msg0_id(alloc, sel_registerName(c"init".as_ptr()));
            if observer.is_null() {
                return;
            }
            let center = msg0_id(nc_cls, sel_registerName(c"defaultCenter".as_ptr()));
            if center.is_null() {
                return;
            }
            let notif_name = NSTextInputContextKeyboardSelectionDidChangeNotification;
            if notif_name.is_null() {
                return;
            }
            msg4_add_observer(
                center,
                sel_registerName(c"addObserver:selector:name:object:".as_ptr()),
                observer,
                cb_sel,
                notif_name,
                std::ptr::null_mut(),
            );
        });
    }

    fn encode_rect_key(rect: egui::Rect) -> u64 {
        let x = rect.min.x.round().clamp(-32000.0, 32000.0) as i16 as u16;
        let y = rect.min.y.round().clamp(-32000.0, 32000.0) as i16 as u16;
        let w = rect.width().round().clamp(0.0, 65000.0) as u16;
        let h = rect.height().round().clamp(0.0, 65000.0) as u16;
        ((x as u64) << 48) | ((y as u64) << 32) | ((w as u64) << 16) | (h as u64)
    }

    pub fn install() {
        INSTALL_ONCE.call_once(|| unsafe {
            ensure_view_hooked();
            register_input_source_observer();
        });
    }

    pub fn set_egui_ctx(ctx: egui::Context) {
        *EGUI_CTX.lock().unwrap_or_else(|e| e.into_inner()) = Some(ctx);
    }

    pub fn sync_ime_rect(cursor_rect: Option<egui::Rect>) {
        let Some(rect) = cursor_rect else {
            IME_ACTIVE.store(false, Ordering::Release);
            LAST_RECT_KEY.store(0, Ordering::Release);
            return;
        };
        unsafe { ensure_view_hooked() };
        let was_active = IME_ACTIVE.swap(true, Ordering::AcqRel);
        let key = encode_rect_key(rect);
        let prev_key = LAST_RECT_KEY.swap(key, Ordering::AcqRel);
        if !was_active || prev_key != key {
            unsafe { notify_input_context(!was_active) };
        }
    }
}
