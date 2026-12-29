use std::path::{Path, PathBuf};

pub struct ClipboardImage {
    pub bytes: Vec<u8>,
    pub ext: &'static str,
}

pub fn read_clipboard_image() -> Option<ClipboardImage> {
    #[cfg(target_os = "macos")]
    {
        macos::read_clipboard_image()
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

pub fn read_clipboard_file_url_image() -> Option<ClipboardImage> {
    #[cfg(target_os = "macos")]
    {
        macos::read_clipboard_file_url_image()
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

/// Encode raw RGBA8 pixel bytes into a PNG byte vector (used as fallback for `Event::PasteImage`).
pub fn encode_rgba_to_png(width: usize, height: usize, rgba: &[u8]) -> Option<Vec<u8>> {
    if width == 0 || height == 0 || rgba.len() != width * height * 4 {
        return None;
    }
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, width as u32, height as u32);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().ok()?;
        writer.write_image_data(rgba).ok()?;
    }
    Some(out)
}

/// Sanitize a sibling attachments folder name (defaults to `"assets"` if blank or unsafe).
pub fn sanitize_attachments_folder(raw: &str) -> String {
    let trimmed = raw.trim().trim_matches('/').trim_matches('\\');
    if trimmed.is_empty()
        || trimmed.contains("..")
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed == "."
    {
        "assets".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Save `img` into `<doc_dir>/<attachments_folder>/Pasted image YYYYMMDD-HHMMSS.<ext>`.
/// Returns `(saved_abs_path, wiki_target_rel_path)`.
pub fn save_clipboard_image(
    doc_path: &Path,
    attachments_folder: &str,
    img: &ClipboardImage,
) -> Result<(PathBuf, String), String> {
    let parent = doc_path
        .parent()
        .ok_or_else(|| "无法确定当前文件所在目录".to_string())?;
    let folder = sanitize_attachments_folder(attachments_folder);
    let target_dir = parent.join(&folder);
    std::fs::create_dir_all(&target_dir)
        .map_err(|e| format!("创建附件文件夹失败: {e}"))?;

    let stamp = local_timestamp_compact();
    let mut seq = 0usize;
    let (file_name, abs_path) = loop {
        let name = if seq == 0 {
            format!("Pasted image {stamp}.{}", img.ext)
        } else {
            format!("Pasted image {stamp}-{seq}.{}", img.ext)
        };
        let candidate = target_dir.join(&name);
        if !candidate.exists() {
            break (name, candidate);
        }
        seq += 1;
    };

    std::fs::write(&abs_path, &img.bytes)
        .map_err(|e| format!("写入图片失败: {e}"))?;
    let wiki_target = format!("{folder}/{file_name}");
    Ok((abs_path, wiki_target))
}

fn local_timestamp_compact() -> String {
    #[cfg(unix)]
    {
        #[cfg(target_os = "macos")]
        #[repr(C)]
        struct Tm {
            tm_sec: i32,
            tm_min: i32,
            tm_hour: i32,
            tm_mday: i32,
            tm_mon: i32,
            tm_year: i32,
            tm_wday: i32,
            tm_yday: i32,
            tm_isdst: i32,
            tm_gmtoff: isize,
            tm_zone: *const std::ffi::c_char,
        }

        #[cfg(not(target_os = "macos"))]
        #[repr(C)]
        struct Tm {
            tm_sec: i32,
            tm_min: i32,
            tm_hour: i32,
            tm_mday: i32,
            tm_mon: i32,
            tm_year: i32,
            tm_wday: i32,
            tm_yday: i32,
            tm_isdst: i32,
            tm_gmtoff: isize,
            tm_zone: *const std::ffi::c_char,
        }

        unsafe extern "C" {
            fn time(t: *mut i64) -> i64;
            fn localtime_r(t: *const i64, tm: *mut Tm) -> *mut Tm;
        }

        unsafe {
            let mut now = 0i64;
            time(&mut now);
            let mut tm = std::mem::zeroed::<Tm>();
            if !localtime_r(&now, &mut tm).is_null() {
                return format!(
                    "{:04}{:02}{:02}-{:02}{:02}{:02}",
                    tm.tm_year + 1900,
                    tm.tm_mon + 1,
                    tm.tm_mday,
                    tm.tm_hour,
                    tm.tm_min,
                    tm.tm_sec
                );
            }
        }
    }
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format!("{secs}")
}

#[cfg(target_os = "macos")]
mod macos {
    use super::ClipboardImage;
    use std::ffi::{c_char, c_void, CStr, CString};
    use std::path::Path;

    type Id = *mut c_void;
    type Sel = *mut c_void;
    type CFTypeRef = *const c_void;
    type CFDataRef = *const c_void;
    type CFMutableDataRef = *mut c_void;
    type CFStringRef = *const c_void;
    type CGImageSourceRef = *mut c_void;
    type CGImageDestinationRef = *mut c_void;
    type CGImageRef = *mut c_void;

    const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;

    #[link(name = "AppKit", kind = "framework")]
    unsafe extern "C" {}

    #[link(name = "objc", kind = "dylib")]
    unsafe extern "C" {
        fn objc_getClass(name: *const c_char) -> Id;
        fn sel_registerName(name: *const c_char) -> Sel;
        fn objc_msgSend();
        fn objc_autoreleasePoolPush() -> *mut c_void;
        fn objc_autoreleasePoolPop(pool: *mut c_void);
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFDataCreate(
            allocator: CFTypeRef,
            bytes: *const u8,
            length: isize,
        ) -> CFDataRef;
        fn CFDataCreateMutable(allocator: CFTypeRef, capacity: isize) -> CFMutableDataRef;
        fn CFDataGetLength(the_data: CFDataRef) -> isize;
        fn CFDataGetBytePtr(the_data: CFDataRef) -> *const u8;
        fn CFStringCreateWithCString(
            alloc: CFTypeRef,
            c_str: *const c_char,
            encoding: u32,
        ) -> CFStringRef;
        fn CFRelease(cf: CFTypeRef);
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGImageRelease(image: CGImageRef);
    }

    #[link(name = "ImageIO", kind = "framework")]
    unsafe extern "C" {
        fn CGImageSourceCreateWithData(data: CFDataRef, options: CFTypeRef) -> CGImageSourceRef;
        fn CGImageSourceCreateImageAtIndex(
            isrc: CGImageSourceRef,
            index: usize,
            options: CFTypeRef,
        ) -> CGImageRef;
        fn CGImageDestinationCreateWithData(
            data: CFMutableDataRef,
            uti: CFStringRef,
            count: usize,
            options: CFTypeRef,
        ) -> CGImageDestinationRef;
        fn CGImageDestinationAddImage(
            idst: CGImageDestinationRef,
            image: CGImageRef,
            properties: CFTypeRef,
        );
        fn CGImageDestinationFinalize(idst: CGImageDestinationRef) -> bool;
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

    #[inline]
    unsafe fn msg0(obj: Id, sel: Sel) -> Id {
        let f: unsafe extern "C" fn(Id, Sel) -> Id = unsafe { std::mem::transmute(objc_msgSend as *const ()) };
        unsafe { f(obj, sel) }
    }

    #[inline]
    unsafe fn msg1_id(obj: Id, sel: Sel, arg: Id) -> Id {
        let f: unsafe extern "C" fn(Id, Sel, Id) -> Id = unsafe { std::mem::transmute(objc_msgSend as *const ()) };
        unsafe { f(obj, sel, arg) }
    }

    #[inline]
    unsafe fn msg1_cstr(obj: Id, sel: Sel, arg: *const c_char) -> Id {
        let f: unsafe extern "C" fn(Id, Sel, *const c_char) -> Id =
            unsafe { std::mem::transmute(objc_msgSend as *const ()) };
        unsafe { f(obj, sel, arg) }
    }

    #[inline]
    unsafe fn msg0_usize(obj: Id, sel: Sel) -> usize {
        let f: unsafe extern "C" fn(Id, Sel) -> usize =
            unsafe { std::mem::transmute(objc_msgSend as *const ()) };
        unsafe { f(obj, sel) }
    }

    #[inline]
    unsafe fn msg0_ptr(obj: Id, sel: Sel) -> *const u8 {
        let f: unsafe extern "C" fn(Id, Sel) -> *const u8 =
            unsafe { std::mem::transmute(objc_msgSend as *const ()) };
        unsafe { f(obj, sel) }
    }

    #[inline]
    unsafe fn msg0_cstr(obj: Id, sel: Sel) -> *const c_char {
        let f: unsafe extern "C" fn(Id, Sel) -> *const c_char =
            unsafe { std::mem::transmute(objc_msgSend as *const ()) };
        unsafe { f(obj, sel) }
    }

    unsafe fn ns_string(s: &str) -> Id {
        let cls = unsafe { objc_getClass(c"NSString".as_ptr()) };
        let sel = unsafe { sel_registerName(c"stringWithUTF8String:".as_ptr()) };
        let Ok(cs) = CString::new(s) else {
            return std::ptr::null_mut();
        };
        unsafe { msg1_cstr(cls, sel, cs.as_ptr()) }
    }

    unsafe fn ns_data_to_vec(data: Id) -> Option<Vec<u8>> {
        if data.is_null() {
            return None;
        }
        let len = unsafe { msg0_usize(data, sel_registerName(c"length".as_ptr())) };
        if len == 0 {
            return None;
        }
        let ptr = unsafe { msg0_ptr(data, sel_registerName(c"bytes".as_ptr())) };
        if ptr.is_null() {
            return None;
        }
        Some(unsafe { std::slice::from_raw_parts(ptr, len) }.to_vec())
    }

    unsafe fn encode_to_png(raw: &[u8]) -> Option<Vec<u8>> {
        let cf_in = unsafe { CFDataCreate(std::ptr::null(), raw.as_ptr(), raw.len() as isize) };
        if cf_in.is_null() {
            return None;
        }
        let src = unsafe { CGImageSourceCreateWithData(cf_in, std::ptr::null()) };
        unsafe { CFRelease(cf_in) };
        if src.is_null() {
            return None;
        }
        let img = unsafe { CGImageSourceCreateImageAtIndex(src, 0, std::ptr::null()) };
        unsafe { CFRelease(src) };
        if img.is_null() {
            return None;
        }

        let cf_out = unsafe { CFDataCreateMutable(std::ptr::null(), 0) };
        let uti = unsafe {
            CFStringCreateWithCString(
                std::ptr::null(),
                c"public.png".as_ptr(),
                K_CF_STRING_ENCODING_UTF8,
            )
        };
        let mut png_bytes = None;
        if !cf_out.is_null() && !uti.is_null() {
            let dst = unsafe { CGImageDestinationCreateWithData(cf_out, uti, 1, std::ptr::null()) };
            if !dst.is_null() {
                unsafe { CGImageDestinationAddImage(dst, img, std::ptr::null()) };
                if unsafe { CGImageDestinationFinalize(dst) } {
                    let len = unsafe { CFDataGetLength(cf_out) };
                    let ptr = unsafe { CFDataGetBytePtr(cf_out) };
                    if len > 0 && !ptr.is_null() {
                        png_bytes =
                            Some(unsafe { std::slice::from_raw_parts(ptr, len as usize) }.to_vec());
                    }
                }
                unsafe { CFRelease(dst) };
            }
        }
        if !uti.is_null() {
            unsafe { CFRelease(uti) };
        }
        if !cf_out.is_null() {
            unsafe { CFRelease(cf_out) };
        }
        unsafe { CGImageRelease(img) };
        png_bytes
    }

    fn normalize_image_ext(path: &Path) -> Option<&'static str> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        match ext.as_str() {
            "png" => Some("png"),
            "jpg" => Some("jpg"),
            "jpeg" => Some("jpeg"),
            "webp" => Some("webp"),
            "gif" => Some("gif"),
            "bmp" => Some("bmp"),
            "tif" => Some("tif"),
            "tiff" => Some("tiff"),
            "heic" => Some("heic"),
            _ => None,
        }
    }

    pub fn read_clipboard_image() -> Option<ClipboardImage> {
        unsafe {
            let _pool = AutoReleasePool::new();
            let pb_cls = objc_getClass(c"NSPasteboard".as_ptr());
            if pb_cls.is_null() {
                return None;
            }
            let pb = msg0(pb_cls, sel_registerName(c"generalPasteboard".as_ptr()));
            if pb.is_null() {
                return None;
            }
            let data_for_type = sel_registerName(c"dataForType:".as_ptr());

            // 1. Direct PNG bytes
            let png_type = ns_string("public.png");
            if !png_type.is_null() {
                let data = msg1_id(pb, data_for_type, png_type);
                if let Some(bytes) = ns_data_to_vec(data) {
                    return Some(ClipboardImage { bytes, ext: "png" });
                }
            }

            // 2. TIFF bytes (macOS screenshots / Preview / Safari) -> convert to PNG
            let tiff_type = ns_string("public.tiff");
            if !tiff_type.is_null() {
                let data = msg1_id(pb, data_for_type, tiff_type);
                if let Some(tiff) = ns_data_to_vec(data) {
                    if let Some(bytes) = encode_to_png(&tiff) {
                        return Some(ClipboardImage { bytes, ext: "png" });
                    }
                }
            }

            // 3. Copied image file URL from Finder (`Cmd+C` on an image file)
            read_file_url_image_from_pb(pb)
        }
    }

    pub fn read_clipboard_file_url_image() -> Option<ClipboardImage> {
        unsafe {
            let _pool = AutoReleasePool::new();
            let pb_cls = objc_getClass(c"NSPasteboard".as_ptr());
            if pb_cls.is_null() {
                return None;
            }
            let pb = msg0(pb_cls, sel_registerName(c"generalPasteboard".as_ptr()));
            if pb.is_null() {
                return None;
            }
            read_file_url_image_from_pb(pb)
        }
    }

    unsafe fn read_file_url_image_from_pb(pb: Id) -> Option<ClipboardImage> {
        unsafe {
            let file_url_type = ns_string("public.file-url");
            if !file_url_type.is_null() {
                let str_for_type = sel_registerName(c"stringForType:".as_ptr());
                let ns_url_str = msg1_id(pb, str_for_type, file_url_type);
                if !ns_url_str.is_null() {
                    let url_cls = objc_getClass(c"NSURL".as_ptr());
                    let url = msg1_id(url_cls, sel_registerName(c"URLWithString:".as_ptr()), ns_url_str);
                    if !url.is_null() {
                        let ns_path = msg0(url, sel_registerName(c"path".as_ptr()));
                        if !ns_path.is_null() {
                            let c_path = msg0_cstr(ns_path, sel_registerName(c"UTF8String".as_ptr()));
                            if !c_path.is_null() {
                                if let Ok(path_s) = CStr::from_ptr(c_path).to_str() {
                                    let path = Path::new(path_s);
                                    if path.is_file() {
                                        if let Some(ext) = normalize_image_ext(path) {
                                            if let Ok(bytes) = std::fs::read(path) {
                                                return Some(ClipboardImage { bytes, ext });
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_attachments_folder_safely() {
        assert_eq!(sanitize_attachments_folder("assets"), "assets");
        assert_eq!(sanitize_attachments_folder("  /imgs/  "), "imgs");
        assert_eq!(sanitize_attachments_folder("../escape"), "assets");
        assert_eq!(sanitize_attachments_folder(""), "assets");
    }

    #[test]
    fn saves_clipboard_image_sibling_to_current_file() {
        let dir = std::env::temp_dir().join(format!("obsidian_rs_clip_{}", std::process::id()));
        let sub = dir.join("ch1");
        let _ = std::fs::create_dir_all(&sub);
        let note = sub.join("note.md");
        std::fs::write(&note, "# note\n").unwrap();

        let img = ClipboardImage {
            bytes: vec![137, 80, 78, 71],
            ext: "png",
        };
        let (p1, rel1) = save_clipboard_image(&note, "assets", &img).unwrap();
        assert_eq!(p1.parent().unwrap(), sub.join("assets"));
        assert!(rel1.starts_with("assets/Pasted image "));
        assert!(rel1.ends_with(".png"));
        assert!(p1.is_file());

        let (p2, _rel2) = save_clipboard_image(&note, "assets", &img).unwrap();
        assert_ne!(p1, p2);
        assert!(p2.is_file());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
