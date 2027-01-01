use std::path::Path;

use egui::Color32;

use crate::code_highlight::highlight_code_lines;
use crate::document::{
    parse_callout_body, parse_inlines, parse_page_fragment, CalloutBodyItem, Document,
    InlineSpanKind, TableAlign,
};
use crate::macros::MacroRegistry;
use crate::media_renderer::{
    decode_image_rgba, is_image_path, is_image_target, is_markdown_path, load_note_transclusion,
    resolve_embed_path,
};
use crate::mermaid::{is_mermaid_lang, layout_mermaid, DiagramPrimitive};
use crate::pdf_viewer::is_pdf_path;
use crate::theme::ThemePalette;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PdfPaperSize {
    A4,
    Letter,
}

impl PdfPaperSize {
    pub fn dimensions_pt(self) -> (f64, f64) {
        match self {
            PdfPaperSize::A4 => (595.28, 841.89),
            PdfPaperSize::Letter => (612.0, 792.0),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            PdfPaperSize::A4 => "A4 (210 × 297 mm)",
            PdfPaperSize::Letter => "Letter (8.5 × 11 in)",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PdfFontStyle {
    Sans,
    Serif,
}

impl PdfFontStyle {
    pub fn label(self) -> &'static str {
        match self {
            PdfFontStyle::Sans => "无衬线 (PingFang / Helvetica)",
            PdfFontStyle::Serif => "学术衬线 (Songti / Georgia)",
        }
    }
}

#[derive(Debug, Clone)]
pub struct PdfExportOptions {
    pub paper_size: PdfPaperSize,
    pub font_style: PdfFontStyle,
    pub base_font_size: f64,
    pub include_header_footer: bool,
    pub doc_title: String,
}

impl Default for PdfExportOptions {
    fn default() -> Self {
        Self {
            paper_size: PdfPaperSize::A4,
            font_style: PdfFontStyle::Sans,
            base_font_size: 10.5,
            include_header_footer: true,
            doc_title: String::new(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct PdfExportResult {
    pub pages: usize,
    pub output_path: std::path::PathBuf,
}

pub fn export_markdown_to_pdf(
    doc: &Document,
    source_path: Option<&Path>,
    vault_root: Option<&Path>,
    vault_macros: &MacroRegistry,
    output_path: &Path,
    options: &PdfExportOptions,
) -> Result<PdfExportResult, String> {
    #[cfg(target_os = "macos")]
    {
        let merged_macros = vault_macros.merged_with(&doc.doc_macros);
        mac_pdf::export_impl(doc, source_path, vault_root, &merged_macros, output_path, options)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (doc, source_path, vault_root, vault_macros, output_path, options);
        Err("当前平台暂不支持原生 PDF 导出（仅 macOS CoreGraphics/CoreText）。".to_string())
    }
}

#[cfg(target_os = "macos")]
mod mac_pdf {
    use super::*;
    use std::borrow::Cow;
    use std::collections::HashMap;
    use std::ffi::{c_void, CString};
    use std::os::unix::ffi::OsStrExt;

    use crate::document::BlockKind;
    use ratex_font::{katex_ttf_glyph_char, FontId};
    use ratex_layout::{layout as math_layout, to_display_list, validate_layout, LayoutOptions};
    use ratex_parser::parse as parse_tex;
    use ratex_types::{
        display_item::{DisplayItem, DisplayList},
        path_command::PathCommand,
        Color as TexColor, MathStyle,
    };

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGPoint {
        x: f64,
        y: f64,
    }
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGSize {
        width: f64,
        height: f64,
    }
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGRect {
        origin: CGPoint,
        size: CGSize,
    }

    type CFAllocatorRef = *const c_void;
    type CFURLRef = *const c_void;
    type CFStringRef = *const c_void;
    type CFDataRef = *const c_void;
    type CFDictionaryRef = *const c_void;
    type CFMutableDictionaryRef = *mut c_void;
    type CFAttributedStringRef = *const c_void;
    type CGContextRef = *mut c_void;
    type CGColorSpaceRef = *mut c_void;
    type CGColorRef = *mut c_void;
    type CGDataProviderRef = *mut c_void;
    type CGFontRef = *mut c_void;
    type CGImageRef = *mut c_void;
    type CGImageSourceRef = *mut c_void;
    type CTFontRef = *const c_void;
    type CTLineRef = *const c_void;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CFRange {
        location: isize,
        length: isize,
    }

    const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
    const K_CF_NUMBER_SINT32_TYPE: isize = 3;
    const K_CG_IMAGE_ALPHA_NONE: u32 = 0;
    const K_CG_IMAGE_ALPHA_PREMULTIPLIED_LAST: u32 = 1;
    const K_CG_LINE_CAP_BUTT: i32 = 0;
    const K_CG_LINE_CAP_ROUND: i32 = 1;
    const K_CG_LINE_JOIN_ROUND: i32 = 1;

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFURLCreateFromFileSystemRepresentation(
            alloc: CFAllocatorRef,
            buf: *const u8,
            len: isize,
            is_dir: u8,
        ) -> CFURLRef;
        fn CFURLCreateWithString(
            alloc: CFAllocatorRef,
            url_str: CFStringRef,
            base: CFURLRef,
        ) -> CFURLRef;
        fn CFStringCreateWithCString(
            alloc: CFAllocatorRef,
            c_str: *const i8,
            encoding: u32,
        ) -> CFStringRef;
        fn CFDataCreate(alloc: CFAllocatorRef, bytes: *const u8, length: isize) -> CFDataRef;
        fn CFDictionaryCreateMutable(
            alloc: CFAllocatorRef,
            capacity: isize,
            key_cb: *const c_void,
            val_cb: *const c_void,
        ) -> CFMutableDictionaryRef;
        fn CFDictionarySetValue(
            dict: CFMutableDictionaryRef,
            key: *const c_void,
            value: *const c_void,
        );
        fn CFDictionaryGetValue(dict: CFDictionaryRef, key: *const c_void) -> *const c_void;
        fn CFNumberGetValue(number: *const c_void, the_type: isize, value_ptr: *mut c_void) -> u8;
        fn CFEqual(cf1: *const c_void, cf2: *const c_void) -> u8;
        fn CFAttributedStringCreate(
            alloc: CFAllocatorRef,
            str_ref: CFStringRef,
            attributes: CFDictionaryRef,
        ) -> CFAttributedStringRef;
        fn CFRelease(cf: *const c_void);

        static kCFTypeDictionaryKeyCallBacks: c_void;
        static kCFTypeDictionaryValueCallBacks: c_void;
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGPDFContextCreateWithURL(
            url: CFURLRef,
            media_box: *const CGRect,
            aux_info: CFDictionaryRef,
        ) -> CGContextRef;
        fn CGPDFContextBeginPage(ctx: CGContextRef, page_info: CFDictionaryRef);
        fn CGPDFContextEndPage(ctx: CGContextRef);
        fn CGPDFContextClose(ctx: CGContextRef);
        fn CGPDFContextSetURLForRect(ctx: CGContextRef, url: CFURLRef, rect: CGRect);
        fn CGPDFContextAddDestinationAtPoint(
            ctx: CGContextRef,
            name: CFStringRef,
            point: CGPoint,
        );
        fn CGPDFContextSetDestinationForRect(
            ctx: CGContextRef,
            name: CFStringRef,
            rect: CGRect,
        );

        fn CGColorSpaceCreateDeviceRGB() -> CGColorSpaceRef;
        fn CGColorSpaceRelease(space: CGColorSpaceRef);
        fn CGColorCreate(space: CGColorSpaceRef, components: *const f64) -> CGColorRef;
        fn CGColorRelease(color: CGColorRef);
        fn CGDataProviderCreateWithCFData(data: CFDataRef) -> CGDataProviderRef;
        fn CGDataProviderCreateWithData(
            info: *mut c_void,
            data: *const c_void,
            size: usize,
            release_data: Option<unsafe extern "C" fn(*mut c_void, *const c_void, usize)>,
        ) -> CGDataProviderRef;
        fn CGDataProviderRelease(provider: CGDataProviderRef);
        fn CGFontCreateWithDataProvider(provider: CGDataProviderRef) -> CGFontRef;
        fn CGFontRelease(font: CGFontRef);
        fn CGImageCreate(
            width: usize,
            height: usize,
            bits_per_component: usize,
            bits_per_pixel: usize,
            bytes_per_row: usize,
            space: CGColorSpaceRef,
            bitmap_info: u32,
            provider: CGDataProviderRef,
            decode: *const f64,
            should_interpolate: bool,
            intent: i32,
        ) -> CGImageRef;
        fn CGImageCreateWithJPEGDataProvider(
            source: CGDataProviderRef,
            decode: *const f64,
            should_interpolate: bool,
            intent: i32,
        ) -> CGImageRef;
        fn CGImageGetWidth(image: CGImageRef) -> usize;
        fn CGImageGetHeight(image: CGImageRef) -> usize;
        fn CGImageRelease(image: CGImageRef);

        fn CGContextRelease(ctx: CGContextRef);
        fn CGContextSaveGState(ctx: CGContextRef);
        fn CGContextRestoreGState(ctx: CGContextRef);
        fn CGContextSetRGBFillColor(ctx: CGContextRef, r: f64, g: f64, b: f64, a: f64);
        fn CGContextSetRGBStrokeColor(ctx: CGContextRef, r: f64, g: f64, b: f64, a: f64);
        fn CGContextSetLineWidth(ctx: CGContextRef, width: f64);
        fn CGContextSetLineCap(ctx: CGContextRef, cap: i32);
        fn CGContextSetLineJoin(ctx: CGContextRef, join: i32);
        fn CGContextSetLineDash(
            ctx: CGContextRef,
            phase: f64,
            lengths: *const f64,
            count: usize,
        );
        fn CGContextBeginPath(ctx: CGContextRef);
        fn CGContextMoveToPoint(ctx: CGContextRef, x: f64, y: f64);
        fn CGContextAddLineToPoint(ctx: CGContextRef, x: f64, y: f64);
        fn CGContextAddQuadCurveToPoint(ctx: CGContextRef, cpx: f64, cpy: f64, x: f64, y: f64);
        fn CGContextAddCurveToPoint(
            ctx: CGContextRef,
            cp1x: f64,
            cp1y: f64,
            cp2x: f64,
            cp2y: f64,
            x: f64,
            y: f64,
        );
        fn CGContextAddArc(
            ctx: CGContextRef,
            x: f64,
            y: f64,
            radius: f64,
            start_angle: f64,
            end_angle: f64,
            clockwise: i32,
        );
        fn CGContextAddEllipseInRect(ctx: CGContextRef, rect: CGRect);
        fn CGContextClosePath(ctx: CGContextRef);
        fn CGContextFillPath(ctx: CGContextRef);
        fn CGContextEOFillPath(ctx: CGContextRef);
        fn CGContextStrokePath(ctx: CGContextRef);
        fn CGContextFillRect(ctx: CGContextRef, rect: CGRect);
        fn CGContextStrokeRect(ctx: CGContextRef, rect: CGRect);
        fn CGContextDrawImage(ctx: CGContextRef, rect: CGRect, image: CGImageRef);
        fn CGContextSetTextPosition(ctx: CGContextRef, x: f64, y: f64);
        fn CGContextSetTextMatrix(ctx: CGContextRef, t: CGAffineTransform);
    }

    #[link(name = "ImageIO", kind = "framework")]
    unsafe extern "C" {
        static kCGImagePropertyOrientation: *const c_void;
        static kCGImagePropertyColorModel: *const c_void;
        static kCGImagePropertyColorModelRGB: *const c_void;
        static kCGImagePropertyColorModelGray: *const c_void;

        fn CGImageSourceCreateWithData(
            data: CFDataRef,
            options: CFDictionaryRef,
        ) -> CGImageSourceRef;
        fn CGImageSourceCopyPropertiesAtIndex(
            isrc: CGImageSourceRef,
            index: usize,
            options: CFDictionaryRef,
        ) -> CFDictionaryRef;
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGAffineTransform {
        a: f64,
        b: f64,
        c: f64,
        d: f64,
        tx: f64,
        ty: f64,
    }

    #[link(name = "CoreText", kind = "framework")]
    unsafe extern "C" {
        fn CTFontCreateWithName(
            name: CFStringRef,
            size: f64,
            matrix: *const CGAffineTransform,
        ) -> CTFontRef;
        fn CTFontCreateWithGraphicsFont(
            graphics_font: CGFontRef,
            size: f64,
            matrix: *const c_void,
            attributes: *const c_void,
        ) -> CTFontRef;
        fn CTFontCreateCopyWithSymbolicTraits(
            font: CTFontRef,
            size: f64,
            matrix: *const CGAffineTransform,
            sym_trait_value: u32,
            sym_trait_mask: u32,
        ) -> CTFontRef;
        fn CTFontCreateForString(
            current_font: CTFontRef,
            string: CFStringRef,
            range: CFRange,
        ) -> CTFontRef;
        fn CTFontGetGlyphsForCharacters(
            font: CTFontRef,
            characters: *const u16,
            glyphs: *mut u16,
            count: isize,
        ) -> bool;
        fn CTFontDrawGlyphs(
            font: CTFontRef,
            glyphs: *const u16,
            positions: *const CGPoint,
            count: usize,
            context: CGContextRef,
        );
        fn CTLineCreateWithAttributedString(attr_str: CFAttributedStringRef) -> CTLineRef;
        fn CTLineGetTypographicBounds(
            line: CTLineRef,
            ascent: *mut f64,
            descent: *mut f64,
            leading: *mut f64,
        ) -> f64;
        fn CTLineDraw(line: CTLineRef, ctx: CGContextRef);

        static kCTFontAttributeName: CFStringRef;
        static kCTForegroundColorAttributeName: CFStringRef;
    }

    const K_CT_FONT_BOLD_TRAIT: u32 = 1 << 1;
    const K_CT_FONT_ITALIC_TRAIT: u32 = 1 << 0;

    fn cf_str(s: &str) -> CFStringRef {
        let c = CString::new(s.replace('\0', "")).unwrap_or_else(|_| CString::new("").unwrap());
        unsafe { CFStringCreateWithCString(std::ptr::null(), c.as_ptr(), K_CF_STRING_ENCODING_UTF8) }
    }

    fn rgba_f64(c: Color32) -> (f64, f64, f64, f64) {
        (
            c.r() as f64 / 255.0,
            c.g() as f64 / 255.0,
            c.b() as f64 / 255.0,
            c.a() as f64 / 255.0,
        )
    }

    fn katex_ttf_filename(font_id: FontId) -> Option<&'static str> {
        match font_id {
            FontId::MainRegular => Some("KaTeX_Main-Regular.ttf"),
            FontId::MainBold => Some("KaTeX_Main-Bold.ttf"),
            FontId::MainItalic => Some("KaTeX_Main-Italic.ttf"),
            FontId::MainBoldItalic => Some("KaTeX_Main-BoldItalic.ttf"),
            FontId::MathItalic => Some("KaTeX_Math-Italic.ttf"),
            FontId::MathBoldItalic => Some("KaTeX_Math-BoldItalic.ttf"),
            FontId::AmsRegular => Some("KaTeX_AMS-Regular.ttf"),
            FontId::CaligraphicRegular => Some("KaTeX_Caligraphic-Regular.ttf"),
            FontId::FrakturRegular => Some("KaTeX_Fraktur-Regular.ttf"),
            FontId::FrakturBold => Some("KaTeX_Fraktur-Bold.ttf"),
            FontId::SansSerifRegular => Some("KaTeX_SansSerif-Regular.ttf"),
            FontId::SansSerifBold => Some("KaTeX_SansSerif-Bold.ttf"),
            FontId::SansSerifItalic => Some("KaTeX_SansSerif-Italic.ttf"),
            FontId::ScriptRegular => Some("KaTeX_Script-Regular.ttf"),
            FontId::TypewriterRegular => Some("KaTeX_Typewriter-Regular.ttf"),
            FontId::Size1Regular => Some("KaTeX_Size1-Regular.ttf"),
            FontId::Size2Regular => Some("KaTeX_Size2-Regular.ttf"),
            FontId::Size3Regular => Some("KaTeX_Size3-Regular.ttf"),
            FontId::Size4Regular => Some("KaTeX_Size4-Regular.ttf"),
            FontId::CjkRegular | FontId::CjkFallback | FontId::EmojiFallback => None,
        }
    }

    struct MathFontCache {
        cg_fonts: HashMap<FontId, Option<CGFontRef>>,
        ct_fonts: HashMap<(FontId, u32), CTFontRef>,
        fallback_fonts: HashMap<u32, CTFontRef>,
    }

    impl MathFontCache {
        fn new() -> Self {
            Self {
                cg_fonts: HashMap::new(),
                ct_fonts: HashMap::new(),
                fallback_fonts: HashMap::new(),
            }
        }

        fn cg_font(&mut self, font_id: FontId) -> Option<CGFontRef> {
            if let Some(&cached) = self.cg_fonts.get(&font_id) {
                return cached;
            }
            let font_opt = katex_ttf_filename(font_id)
                .and_then(ratex_katex_fonts::ttf_bytes)
                .and_then(|bytes| unsafe {
                    let prov = match bytes {
                        Cow::Borrowed(static_bytes) => CGDataProviderCreateWithData(
                            std::ptr::null_mut(),
                            static_bytes.as_ptr() as *const c_void,
                            static_bytes.len(),
                            None,
                        ),
                        Cow::Owned(owned) => {
                            let cf = CFDataCreate(
                                std::ptr::null(),
                                owned.as_ptr(),
                                owned.len() as isize,
                            );
                            if cf.is_null() {
                                return None;
                            }
                            let p = CGDataProviderCreateWithCFData(cf);
                            CFRelease(cf);
                            p
                        }
                    };
                    if prov.is_null() {
                        return None;
                    }
                    let cg = CGFontCreateWithDataProvider(prov);
                    CGDataProviderRelease(prov);
                    if cg.is_null() { None } else { Some(cg) }
                });
            self.cg_fonts.insert(font_id, font_opt);
            font_opt
        }

        fn ct_font(&mut self, font_id: FontId, size_pt: f64) -> Option<CTFontRef> {
            let size_key = (size_pt.max(0.1) * 100.0).round() as u32;
            if let Some(&cached) = self.ct_fonts.get(&(font_id, size_key)) {
                return Some(cached);
            }
            let cg = self.cg_font(font_id)?;
            let ct = unsafe {
                CTFontCreateWithGraphicsFont(
                    cg,
                    size_key as f64 / 100.0,
                    std::ptr::null(),
                    std::ptr::null(),
                )
            };
            if ct.is_null() {
                return None;
            }
            self.ct_fonts.insert((font_id, size_key), ct);
            Some(ct)
        }

        fn fallback_base_font(&mut self, size_pt: f64, prefer_serif: bool) -> CTFontRef {
            let size_key = ((size_pt.max(0.1) * 100.0).round() as u32)
                | if prefer_serif { 0x8000_0000 } else { 0 };
            if let Some(&cached) = self.fallback_fonts.get(&size_key) {
                return cached;
            }
            let real_size = (size_key & 0x7FFF_FFFF) as f64 / 100.0;
            let family = if prefer_serif { "Songti SC" } else { "PingFang SC" };
            unsafe {
                let name = cf_str(family);
                let mut font = CTFontCreateWithName(name, real_size, std::ptr::null());
                CFRelease(name);
                if font.is_null() {
                    let fb = cf_str("Helvetica");
                    font = CTFontCreateWithName(fb, real_size, std::ptr::null());
                    CFRelease(fb);
                }
                if !font.is_null() {
                    self.fallback_fonts.insert(size_key, font);
                }
                font
            }
        }
    }

    impl Drop for MathFontCache {
        fn drop(&mut self) {
            unsafe {
                for (_, ct) in self.ct_fonts.drain() {
                    if !ct.is_null() {
                        CFRelease(ct);
                    }
                }
                for (_, ct) in self.fallback_fonts.drain() {
                    if !ct.is_null() {
                        CFRelease(ct);
                    }
                }
                for (_, cg_opt) in self.cg_fonts.drain() {
                    if let Some(cg) = cg_opt {
                        CGFontRelease(cg);
                    }
                }
            }
        }
    }

    struct MathVector {
        dlist: DisplayList,
        em_pt: f64,
        pad_pt: f64,
        w_pt: f64,
        h_pt: f64,
        depth_pt: f64,
    }

    impl MathVector {
        fn scale_by(&mut self, scale: f64) {
            self.em_pt *= scale;
            self.pad_pt *= scale;
            self.w_pt *= scale;
            self.h_pt *= scale;
            self.depth_pt *= scale;
        }
    }

    fn render_math_vector(
        tex: &str,
        macros: &MacroRegistry,
        font_size_pt: f64,
        display: bool,
        ink: Color32,
    ) -> Result<MathVector, String> {
        let expanded = crate::math_symbols::expand_formula(macros, tex);
        let nodes = parse_tex(&expanded).map_err(|e| format!("{e:?}"))?;
        let opts = LayoutOptions::default()
            .with_style(if display {
                MathStyle::Display
            } else {
                MathStyle::Text
            })
            .with_color(TexColor::new(
                ink.r() as f32 / 255.0,
                ink.g() as f32 / 255.0,
                ink.b() as f32 / 255.0,
                1.0,
            ));
        let lbox = math_layout(&nodes, &opts);
        validate_layout(&lbox).map_err(|e| format!("{e:?}"))?;
        let dlist = to_display_list(&lbox);
        let pad_pt = if display { 3.0 } else { 1.0 };
        let em_pt = font_size_pt;
        let w_pt = dlist.width * em_pt + pad_pt * 2.0;
        let h_pt = (dlist.height + dlist.depth) * em_pt + pad_pt * 2.0;
        let depth_pt = dlist.depth * em_pt + pad_pt;
        Ok(MathVector {
            dlist,
            em_pt,
            pad_pt,
            w_pt,
            h_pt,
            depth_pt,
        })
    }

    fn try_load_jpeg_passthrough(path: &Path) -> Option<(CGImageRef, usize, usize)> {
        let bytes = std::fs::read(path).ok()?;
        // JPEG magic bytes (SOI + marker prefix)
        if bytes.len() < 4 || bytes[0] != 0xFF || bytes[1] != 0xD8 || bytes[2] != 0xFF {
            return None;
        }
        unsafe {
            let cf_data = CFDataCreate(std::ptr::null(), bytes.as_ptr(), bytes.len() as isize);
            if cf_data.is_null() {
                return None;
            }
            let src = CGImageSourceCreateWithData(cf_data, std::ptr::null());
            if src.is_null() {
                CFRelease(cf_data);
                return None;
            }
            let props = CGImageSourceCopyPropertiesAtIndex(src, 0, std::ptr::null());
            CFRelease(src);
            let mut safe_to_passthrough = true;
            if !props.is_null() {
                let orient_ref = CFDictionaryGetValue(props, kCGImagePropertyOrientation);
                if !orient_ref.is_null() {
                    let mut orient: i32 = 1;
                    if CFNumberGetValue(
                        orient_ref,
                        K_CF_NUMBER_SINT32_TYPE,
                        &mut orient as *mut i32 as *mut c_void,
                    ) != 0
                        && orient != 1
                    {
                        safe_to_passthrough = false;
                    }
                }
                let model_ref = CFDictionaryGetValue(props, kCGImagePropertyColorModel);
                if !model_ref.is_null() {
                    let is_rgb = CFEqual(model_ref, kCGImagePropertyColorModelRGB) != 0;
                    let is_gray = CFEqual(model_ref, kCGImagePropertyColorModelGray) != 0;
                    if !is_rgb && !is_gray {
                        safe_to_passthrough = false;
                    }
                }
                CFRelease(props);
            }
            if !safe_to_passthrough {
                CFRelease(cf_data);
                return None;
            }
            let prov = CGDataProviderCreateWithCFData(cf_data);
            CFRelease(cf_data);
            if prov.is_null() {
                return None;
            }
            let img = CGImageCreateWithJPEGDataProvider(prov, std::ptr::null(), true, 0);
            CGDataProviderRelease(prov);
            if img.is_null() {
                return None;
            }
            let w = CGImageGetWidth(img);
            let h = CGImageGetHeight(img);
            if w == 0 || h == 0 {
                CGImageRelease(img);
                return None;
            }
            Some((img, w, h))
        }
    }

    /// Pre-multiply RGBA buffer for CoreGraphics `kCGImageAlphaPremultipliedLast`.
    fn premultiply_rgba(src: &[u8]) -> Vec<u8> {
        let mut out = src.to_vec();
        for px in out.chunks_exact_mut(4) {
            let a = px[3] as u32;
            if a < 255 {
                px[0] = ((px[0] as u32 * a + 127) / 255) as u8;
                px[1] = ((px[1] as u32 * a + 127) / 255) as u8;
                px[2] = ((px[2] as u32 * a + 127) / 255) as u8;
            }
        }
        out
    }

    struct PdfWriter<'a> {
        ctx: CGContextRef,
        cs: CGColorSpaceRef,
        page_w: f64,
        page_h: f64,
        margin_x: f64,
        margin_top: f64,
        margin_bot: f64,
        y: f64, // distance from top of page
        page_num: usize,
        page_open: bool,
        palette: ThemePalette,
        font_style: PdfFontStyle,
        base_fs: f64,
        include_hf: bool,
        doc_title: String,
        macros: &'a MacroRegistry,
        source_path: Option<&'a Path>,
        vault_root: Option<&'a Path>,
        math_fonts: MathFontCache,
    }

    impl<'a> PdfWriter<'a> {
        fn content_w(&self) -> f64 {
            self.page_w - self.margin_x * 2.0
        }

        fn usable_bottom(&self) -> f64 {
            self.page_h - self.margin_bot
        }

        fn cg_y(&self, y_from_top: f64) -> f64 {
            self.page_h - y_from_top
        }

        fn remaining(&self) -> f64 {
            (self.usable_bottom() - self.y).max(0.0)
        }

        fn begin_page(&mut self) {
            if self.page_open {
                self.end_page();
            }
            unsafe {
                CGPDFContextBeginPage(self.ctx, std::ptr::null());
                CGContextSetRGBFillColor(self.ctx, 1.0, 1.0, 1.0, 1.0);
                CGContextFillRect(
                    self.ctx,
                    CGRect {
                        origin: CGPoint { x: 0.0, y: 0.0 },
                        size: CGSize {
                            width: self.page_w,
                            height: self.page_h,
                        },
                    },
                );
            }
            self.page_open = true;
            self.page_num += 1;
            self.y = self.margin_top;

            if self.include_hf && self.page_num > 1 && !self.doc_title.is_empty() {
                self.draw_text_run(
                    self.margin_x,
                    self.margin_top - 22.0,
                    &self.doc_title.clone(),
                    8.0,
                    self.palette.text_muted,
                    false,
                    false,
                    false,
                );
                self.stroke_line(
                    self.margin_x,
                    self.margin_top - 14.0,
                    self.page_w - self.margin_x,
                    self.margin_top - 14.0,
                    self.palette.border,
                    0.5,
                    false,
                );
            }
        }

        fn end_page(&mut self) {
            if !self.page_open {
                return;
            }
            if self.include_hf {
                let fy = self.page_h - self.margin_bot + 16.0;
                self.stroke_line(
                    self.margin_x,
                    fy - 6.0,
                    self.page_w - self.margin_x,
                    fy - 6.0,
                    self.palette.border,
                    0.5,
                    false,
                );
                let label = format!("第 {} 页", self.page_num);
                let tw = self.measure_text(&label, 8.0, false, false, false);
                self.draw_text_run(
                    (self.page_w - tw) * 0.5,
                    fy + 6.0,
                    &label,
                    8.0,
                    self.palette.text_muted,
                    false,
                    false,
                    false,
                );
            }
            unsafe {
                CGPDFContextEndPage(self.ctx);
            }
            self.page_open = false;
        }

        fn ensure_space(&mut self, needed_h: f64) {
            if !self.page_open {
                self.begin_page();
            } else if self.y > self.margin_top + 1.0 && self.remaining() < needed_h {
                self.begin_page();
            }
        }

        fn create_ct_font(&self, size: f64, bold: bool, italic: bool, mono: bool) -> CTFontRef {
            let family = if mono {
                "Menlo"
            } else {
                match self.font_style {
                    PdfFontStyle::Sans => "PingFang SC",
                    PdfFontStyle::Serif => "Songti SC",
                }
            };
            unsafe {
                let name = cf_str(family);
                let mut font = CTFontCreateWithName(name, size, std::ptr::null());
                CFRelease(name);
                if font.is_null() {
                    let fb = cf_str(if mono { "Courier" } else { "Helvetica" });
                    font = CTFontCreateWithName(fb, size, std::ptr::null());
                    CFRelease(fb);
                }
                let mut traits = 0u32;
                if bold {
                    traits |= K_CT_FONT_BOLD_TRAIT;
                }
                if italic {
                    traits |= K_CT_FONT_ITALIC_TRAIT;
                }
                if traits != 0 && !font.is_null() {
                    let copy = CTFontCreateCopyWithSymbolicTraits(
                        font,
                        size,
                        std::ptr::null(),
                        traits,
                        traits,
                    );
                    if !copy.is_null() {
                        CFRelease(font);
                        return copy;
                    }
                }
                font
            }
        }

        fn make_ct_line(
            &self,
            text: &str,
            size: f64,
            color: Color32,
            bold: bool,
            italic: bool,
            mono: bool,
        ) -> (CTLineRef, f64, f64, f64) {
            unsafe {
                let s = cf_str(text);
                let font = self.create_ct_font(size, bold, italic, mono);
                let (r, g, b, a) = rgba_f64(color);
                let comps = [r, g, b, a];
                let cg_col = CGColorCreate(self.cs, comps.as_ptr());

                let attrs = CFDictionaryCreateMutable(
                    std::ptr::null(),
                    2,
                    &kCFTypeDictionaryKeyCallBacks,
                    &kCFTypeDictionaryValueCallBacks,
                );
                CFDictionarySetValue(attrs, kCTFontAttributeName, font);
                CFDictionarySetValue(attrs, kCTForegroundColorAttributeName, cg_col);
                let astr = CFAttributedStringCreate(std::ptr::null(), s, attrs);
                let line = CTLineCreateWithAttributedString(astr);
                let mut asc = 0.0;
                let mut desc = 0.0;
                let mut lead = 0.0;
                let w = CTLineGetTypographicBounds(line, &mut asc, &mut desc, &mut lead);

                CFRelease(astr);
                CFRelease(attrs);
                CGColorRelease(cg_col);
                CFRelease(font);
                CFRelease(s);
                (line, w, asc, desc)
            }
        }

        fn measure_text(
            &self,
            text: &str,
            size: f64,
            bold: bool,
            italic: bool,
            mono: bool,
        ) -> f64 {
            if text.is_empty() {
                return 0.0;
            }
            let (line, w, _, _) = self.make_ct_line(text, size, self.palette.text_primary, bold, italic, mono);
            unsafe {
                CFRelease(line);
            }
            w
        }

        #[allow(clippy::too_many_arguments)]
        fn draw_text_run(
            &self,
            x: f64,
            baseline_y_from_top: f64,
            text: &str,
            size: f64,
            color: Color32,
            bold: bool,
            italic: bool,
            mono: bool,
        ) -> f64 {
            if text.is_empty() {
                return 0.0;
            }
            let (line, w, _, _) = self.make_ct_line(text, size, color, bold, italic, mono);
            unsafe {
                CGContextSaveGState(self.ctx);
                CGContextSetTextMatrix(
                    self.ctx,
                    CGAffineTransform {
                        a: 1.0,
                        b: 0.0,
                        c: 0.0,
                        d: 1.0,
                        tx: 0.0,
                        ty: 0.0,
                    },
                );
                CGContextSetTextPosition(self.ctx, x, self.cg_y(baseline_y_from_top));
                CTLineDraw(line, self.ctx);
                CGContextRestoreGState(self.ctx);
                CFRelease(line);
            }
            w
        }

        fn fill_rect(&self, x: f64, y_top: f64, w: f64, h: f64, color: Color32) {
            if color.a() == 0 {
                return;
            }
            let (r, g, b, a) = rgba_f64(color);
            unsafe {
                CGContextSetRGBFillColor(self.ctx, r, g, b, a);
                CGContextFillRect(
                    self.ctx,
                    CGRect {
                        origin: CGPoint {
                            x,
                            y: self.cg_y(y_top + h),
                        },
                        size: CGSize {
                            width: w,
                            height: h,
                        },
                    },
                );
            }
        }

        fn stroke_rect(&self, x: f64, y_top: f64, w: f64, h: f64, color: Color32, lw: f64, dashed: bool) {
            if color.a() == 0 {
                return;
            }
            let (r, g, b, a) = rgba_f64(color);
            unsafe {
                CGContextSaveGState(self.ctx);
                CGContextSetRGBStrokeColor(self.ctx, r, g, b, a);
                CGContextSetLineWidth(self.ctx, lw);
                if dashed {
                    let pat = [4.0f64, 3.0f64];
                    CGContextSetLineDash(self.ctx, 0.0, pat.as_ptr(), pat.len());
                }
                CGContextStrokeRect(
                    self.ctx,
                    CGRect {
                        origin: CGPoint {
                            x,
                            y: self.cg_y(y_top + h),
                        },
                        size: CGSize {
                            width: w,
                            height: h,
                        },
                    },
                );
                CGContextRestoreGState(self.ctx);
            }
        }

        #[allow(clippy::too_many_arguments)]
        fn fill_stroke_round_rect(
            &self,
            x: f64,
            y_top: f64,
            w: f64,
            h: f64,
            rad: f64,
            fill: Option<Color32>,
            stroke: Option<(Color32, f64)>,
            dashed: bool,
        ) {
            let rad = rad.min(w * 0.5).min(h * 0.5).max(0.0);
            let x0 = x;
            let x1 = x + w;
            let y0 = self.cg_y(y_top + h);
            let y1 = self.cg_y(y_top);
            let build_path = || unsafe {
                CGContextBeginPath(self.ctx);
                CGContextMoveToPoint(self.ctx, x0 + rad, y0);
                CGContextAddArc(self.ctx, x1 - rad, y0 + rad, rad, -std::f64::consts::FRAC_PI_2, 0.0, 0);
                CGContextAddArc(self.ctx, x1 - rad, y1 - rad, rad, 0.0, std::f64::consts::FRAC_PI_2, 0);
                CGContextAddArc(self.ctx, x0 + rad, y1 - rad, rad, std::f64::consts::FRAC_PI_2, std::f64::consts::PI, 0);
                CGContextAddArc(self.ctx, x0 + rad, y0 + rad, rad, std::f64::consts::PI, 1.5 * std::f64::consts::PI, 0);
                CGContextClosePath(self.ctx);
            };
            if let Some(fc) = fill {
                if fc.a() > 0 {
                    let (r, g, b, a) = rgba_f64(fc);
                    unsafe {
                        CGContextSaveGState(self.ctx);
                        CGContextSetRGBFillColor(self.ctx, r, g, b, a);
                        build_path();
                        CGContextFillPath(self.ctx);
                        CGContextRestoreGState(self.ctx);
                    }
                }
            }
            if let Some((sc, sw)) = stroke {
                if sc.a() > 0 && sw > 0.0 {
                    let (r, g, b, a) = rgba_f64(sc);
                    unsafe {
                        CGContextSaveGState(self.ctx);
                        CGContextSetRGBStrokeColor(self.ctx, r, g, b, a);
                        CGContextSetLineWidth(self.ctx, sw);
                        if dashed {
                            let pat = [4.0f64, 3.0f64];
                            CGContextSetLineDash(self.ctx, 0.0, pat.as_ptr(), pat.len());
                        }
                        build_path();
                        CGContextStrokePath(self.ctx);
                        CGContextRestoreGState(self.ctx);
                    }
                }
            }
        }

        #[allow(clippy::too_many_arguments)]
        fn stroke_line(
            &self,
            x0: f64,
            y0_top: f64,
            x1: f64,
            y1_top: f64,
            color: Color32,
            lw: f64,
            dashed: bool,
        ) {
            let (r, g, b, a) = rgba_f64(color);
            unsafe {
                CGContextSaveGState(self.ctx);
                CGContextSetRGBStrokeColor(self.ctx, r, g, b, a);
                CGContextSetLineWidth(self.ctx, lw);
                CGContextSetLineCap(self.ctx, K_CG_LINE_CAP_ROUND);
                if dashed {
                    let pat = [4.0f64, 3.0f64];
                    CGContextSetLineDash(self.ctx, 0.0, pat.as_ptr(), pat.len());
                }
                CGContextBeginPath(self.ctx);
                CGContextMoveToPoint(self.ctx, x0, self.cg_y(y0_top));
                CGContextAddLineToPoint(self.ctx, x1, self.cg_y(y1_top));
                CGContextStrokePath(self.ctx);
                CGContextRestoreGState(self.ctx);
            }
        }

        fn draw_cg_image(&self, x: f64, y_top: f64, w_pt: f64, h_pt: f64, img: CGImageRef) {
            unsafe {
                CGContextDrawImage(
                    self.ctx,
                    CGRect {
                        origin: CGPoint {
                            x,
                            y: self.cg_y(y_top + h_pt),
                        },
                        size: CGSize {
                            width: w_pt,
                            height: h_pt,
                        },
                    },
                    img,
                );
            }
        }

        fn draw_rgba_image(
            &self,
            x: f64,
            y_top: f64,
            w_pt: f64,
            h_pt: f64,
            w_px: u32,
            h_px: u32,
            rgba_unmul: &[u8],
        ) {
            let opaque = rgba_unmul.chunks_exact(4).all(|px| px[3] == 255);
            let (pixel_buf, bpp, bytes_per_row, bitmap_info) = if opaque {
                // Opaque images omit alpha so CGPDFContext does not emit a redundant /SMask stream.
                let mut rgb = Vec::with_capacity((w_px as usize) * (h_px as usize) * 3);
                for px in rgba_unmul.chunks_exact(4) {
                    rgb.extend_from_slice(&[px[0], px[1], px[2]]);
                }
                (rgb, 24usize, w_px as usize * 3, K_CG_IMAGE_ALPHA_NONE)
            } else {
                (
                    premultiply_rgba(rgba_unmul),
                    32usize,
                    w_px as usize * 4,
                    K_CG_IMAGE_ALPHA_PREMULTIPLIED_LAST,
                )
            };
            unsafe {
                let data = CFDataCreate(
                    std::ptr::null(),
                    pixel_buf.as_ptr(),
                    pixel_buf.len() as isize,
                );
                if data.is_null() {
                    return;
                }
                let prov = CGDataProviderCreateWithCFData(data);
                CFRelease(data);
                if prov.is_null() {
                    return;
                }
                let img = CGImageCreate(
                    w_px as usize,
                    h_px as usize,
                    8,
                    bpp,
                    bytes_per_row,
                    self.cs,
                    bitmap_info,
                    prov,
                    std::ptr::null(),
                    true,
                    0,
                );
                CGDataProviderRelease(prov);
                if img.is_null() {
                    return;
                }
                self.draw_cg_image(x, y_top, w_pt, h_pt, img);
                CGImageRelease(img);
            }
        }

        fn draw_math_vector(&mut self, x: f64, y_top: f64, m: &MathVector) {
            let em_pt = m.em_pt;
            let ox = x + m.pad_pt;
            let oy = y_top + m.pad_pt;
            let prefer_serif = matches!(self.font_style, PdfFontStyle::Serif);
            let identity = CGAffineTransform {
                a: 1.0,
                b: 0.0,
                c: 0.0,
                d: 1.0,
                tx: 0.0,
                ty: 0.0,
            };

            unsafe {
                CGContextSaveGState(self.ctx);
                CGContextSetTextMatrix(self.ctx, identity);

                for item in &m.dlist.items {
                    match item {
                        DisplayItem::GlyphPath {
                            x: gx,
                            y: gy,
                            scale,
                            font,
                            char_code,
                            color,
                        } => {
                            let Some(ch) = char::from_u32(*char_code) else {
                                continue;
                            };
                            let glyph_em = em_pt * *scale;
                            let font_id = FontId::parse(font).unwrap_or(FontId::MainRegular);
                            let px = ox + *gx * em_pt;
                            let py_cg = self.cg_y(oy + *gy * em_pt);

                            let mut drawn = false;
                            if let Some(ct_font) = self.math_fonts.ct_font(font_id, glyph_em) {
                                let mapped = katex_ttf_glyph_char(font_id, *char_code);
                                let mut utf16 = [0u16; 2];
                                let n = mapped.encode_utf16(&mut utf16).len();
                                let mut glyphs = [0u16; 2];
                                if CTFontGetGlyphsForCharacters(
                                    ct_font,
                                    utf16.as_ptr(),
                                    glyphs.as_mut_ptr(),
                                    n as isize,
                                ) && glyphs[0] != 0
                                {
                                    CGContextSetRGBFillColor(
                                        self.ctx,
                                        color.r as f64,
                                        color.g as f64,
                                        color.b as f64,
                                        color.a as f64,
                                    );
                                    let pos = CGPoint { x: px, y: py_cg };
                                    CTFontDrawGlyphs(ct_font, &glyphs[0], &pos, 1, self.ctx);
                                    drawn = true;
                                }
                            }
                            if !drawn && font_id != FontId::MainRegular {
                                if let Some(main_ct) =
                                    self.math_fonts.ct_font(FontId::MainRegular, glyph_em)
                                {
                                    let mut utf16 = [0u16; 2];
                                    let n = ch.encode_utf16(&mut utf16).len();
                                    let mut glyphs = [0u16; 2];
                                    if CTFontGetGlyphsForCharacters(
                                        main_ct,
                                        utf16.as_ptr(),
                                        glyphs.as_mut_ptr(),
                                        n as isize,
                                    ) && glyphs[0] != 0
                                    {
                                        CGContextSetRGBFillColor(
                                            self.ctx,
                                            color.r as f64,
                                            color.g as f64,
                                            color.b as f64,
                                            color.a as f64,
                                        );
                                        let pos = CGPoint { x: px, y: py_cg };
                                        CTFontDrawGlyphs(main_ct, &glyphs[0], &pos, 1, self.ctx);
                                        drawn = true;
                                    }
                                }
                            }
                            if !drawn {
                                let prefer_bold = matches!(
                                    font_id,
                                    FontId::MainBold
                                        | FontId::MainBoldItalic
                                        | FontId::MathBoldItalic
                                        | FontId::FrakturBold
                                        | FontId::SansSerifBold
                                );
                                drawn = crate::math_symbols::draw_stix_fallback_glyph(
                                    self.ctx,
                                    ch,
                                    glyph_em,
                                    prefer_bold,
                                    px,
                                    py_cg,
                                    (
                                        color.r as f64,
                                        color.g as f64,
                                        color.b as f64,
                                        color.a as f64,
                                    ),
                                );
                            }
                            if !drawn {
                                // System CoreText fallback for CJK / rare Unicode / emoji in `\text{...}`.
                                let base =
                                    self.math_fonts.fallback_base_font(glyph_em, prefer_serif);
                                if !base.is_null() {
                                    let mut utf16 = [0u16; 2];
                                    let n = ch.encode_utf16(&mut utf16).len();
                                    let mut s = String::with_capacity(4);
                                    s.push(ch);
                                    let cf_s = cf_str(&s);
                                    let fb = CTFontCreateForString(
                                        base,
                                        cf_s,
                                        CFRange {
                                            location: 0,
                                            length: n as isize,
                                        },
                                    );
                                    CFRelease(cf_s);
                                    if !fb.is_null() {
                                        let mut glyphs = [0u16; 2];
                                        if CTFontGetGlyphsForCharacters(
                                            fb,
                                            utf16.as_ptr(),
                                            glyphs.as_mut_ptr(),
                                            n as isize,
                                        ) && glyphs[0] != 0
                                        {
                                            CGContextSetRGBFillColor(
                                                self.ctx,
                                                color.r as f64,
                                                color.g as f64,
                                                color.b as f64,
                                                color.a as f64,
                                            );
                                            let pos = CGPoint { x: px, y: py_cg };
                                            CTFontDrawGlyphs(fb, &glyphs[0], &pos, 1, self.ctx);
                                        }
                                        CFRelease(fb);
                                    }
                                }
                            }
                        }
                        DisplayItem::Line {
                            x: lx,
                            y: ly,
                            width,
                            thickness,
                            color,
                            dashed,
                        } => {
                            let w_pt = *width * em_pt;
                            let t_pt = (*thickness * em_pt).max(0.32);
                            let x0 = ox + *lx * em_pt;
                            let y_center = oy + *ly * em_pt;
                            if *dashed {
                                let dash = 4.0 * t_pt;
                                let pat = [dash, dash];
                                CGContextSaveGState(self.ctx);
                                CGContextSetRGBStrokeColor(
                                    self.ctx,
                                    color.r as f64,
                                    color.g as f64,
                                    color.b as f64,
                                    color.a as f64,
                                );
                                CGContextSetLineWidth(self.ctx, t_pt);
                                CGContextSetLineCap(self.ctx, K_CG_LINE_CAP_BUTT);
                                CGContextSetLineDash(self.ctx, 0.0, pat.as_ptr(), pat.len());
                                CGContextBeginPath(self.ctx);
                                CGContextMoveToPoint(self.ctx, x0, self.cg_y(y_center));
                                CGContextAddLineToPoint(self.ctx, x0 + w_pt, self.cg_y(y_center));
                                CGContextStrokePath(self.ctx);
                                CGContextRestoreGState(self.ctx);
                            } else {
                                CGContextSetRGBFillColor(
                                    self.ctx,
                                    color.r as f64,
                                    color.g as f64,
                                    color.b as f64,
                                    color.a as f64,
                                );
                                CGContextFillRect(
                                    self.ctx,
                                    CGRect {
                                        origin: CGPoint {
                                            x: x0,
                                            y: self.cg_y(y_center + t_pt * 0.5),
                                        },
                                        size: CGSize {
                                            width: w_pt,
                                            height: t_pt,
                                        },
                                    },
                                );
                            }
                        }
                        DisplayItem::Rect {
                            x: rx,
                            y: ry,
                            width,
                            height,
                            color,
                        } => {
                            CGContextSetRGBFillColor(
                                self.ctx,
                                color.r as f64,
                                color.g as f64,
                                color.b as f64,
                                color.a as f64,
                            );
                            let rw = *width * em_pt;
                            let rh = *height * em_pt;
                            CGContextFillRect(
                                self.ctx,
                                CGRect {
                                    origin: CGPoint {
                                        x: ox + *rx * em_pt,
                                        y: self.cg_y(oy + *ry * em_pt + rh),
                                    },
                                    size: CGSize {
                                        width: rw,
                                        height: rh,
                                    },
                                },
                            );
                        }
                        DisplayItem::Path {
                            x: px,
                            y: py,
                            commands,
                            fill,
                            color,
                        } => {
                            let base_x = ox + *px * em_pt;
                            let base_y = oy + *py * em_pt;
                            let stroke_w = (0.055 * em_pt).max(0.45);
                            if *fill {
                                // Match ratex-render: fill each MoveTo-delimited subpath separately
                                // with even-odd rule so opposite-winding arrow shafts never cancel.
                                CGContextSetRGBFillColor(
                                    self.ctx,
                                    color.r as f64,
                                    color.g as f64,
                                    color.b as f64,
                                    color.a as f64,
                                );
                                let mut start = 0usize;
                                for i in 1..commands.len() {
                                    if matches!(commands[i], PathCommand::MoveTo { .. }) {
                                        self.emit_math_path_segment(
                                            base_x,
                                            base_y,
                                            em_pt,
                                            &commands[start..i],
                                            true,
                                        );
                                        start = i;
                                    }
                                }
                                self.emit_math_path_segment(
                                    base_x,
                                    base_y,
                                    em_pt,
                                    &commands[start..],
                                    true,
                                );
                            } else {
                                CGContextSetRGBStrokeColor(
                                    self.ctx,
                                    color.r as f64,
                                    color.g as f64,
                                    color.b as f64,
                                    color.a as f64,
                                );
                                CGContextSetLineWidth(self.ctx, stroke_w);
                                self.emit_math_path_segment(
                                    base_x,
                                    base_y,
                                    em_pt,
                                    commands,
                                    false,
                                );
                            }
                        }
                    }
                }

                CGContextRestoreGState(self.ctx);
            }
        }

        unsafe fn emit_math_path_segment(
            &self,
            base_x: f64,
            base_y: f64,
            em_pt: f64,
            commands: &[PathCommand],
            fill: bool,
        ) {
            if commands.is_empty() {
                return;
            }
            unsafe {
                CGContextBeginPath(self.ctx);
                for cmd in commands {
                    match *cmd {
                        PathCommand::MoveTo { x, y } => {
                            CGContextMoveToPoint(
                                self.ctx,
                                base_x + x * em_pt,
                                self.cg_y(base_y + y * em_pt),
                            );
                        }
                        PathCommand::LineTo { x, y } => {
                            CGContextAddLineToPoint(
                                self.ctx,
                                base_x + x * em_pt,
                                self.cg_y(base_y + y * em_pt),
                            );
                        }
                        PathCommand::QuadTo { x1, y1, x, y } => {
                            CGContextAddQuadCurveToPoint(
                                self.ctx,
                                base_x + x1 * em_pt,
                                self.cg_y(base_y + y1 * em_pt),
                                base_x + x * em_pt,
                                self.cg_y(base_y + y * em_pt),
                            );
                        }
                        PathCommand::CubicTo {
                            x1,
                            y1,
                            x2,
                            y2,
                            x,
                            y,
                        } => {
                            CGContextAddCurveToPoint(
                                self.ctx,
                                base_x + x1 * em_pt,
                                self.cg_y(base_y + y1 * em_pt),
                                base_x + x2 * em_pt,
                                self.cg_y(base_y + y2 * em_pt),
                                base_x + x * em_pt,
                                self.cg_y(base_y + y * em_pt),
                            );
                        }
                        PathCommand::Close => {
                            CGContextClosePath(self.ctx);
                        }
                    }
                }
                if fill {
                    CGContextEOFillPath(self.ctx);
                } else {
                    CGContextStrokePath(self.ctx);
                }
            }
        }

        fn register_anchor(&self, slug: &str, y_top: f64) {
            if slug.is_empty() {
                return;
            }
            unsafe {
                let name = cf_str(slug);
                CGPDFContextAddDestinationAtPoint(
                    self.ctx,
                    name,
                    CGPoint {
                        x: self.margin_x,
                        y: self.cg_y(y_top),
                    },
                );
                CFRelease(name);
            }
        }

        fn add_link_annotation(&self, x: f64, y_top: f64, w: f64, h: f64, target: &str) {
            let rect = CGRect {
                origin: CGPoint {
                    x,
                    y: self.cg_y(y_top + h),
                },
                size: CGSize {
                    width: w,
                    height: h,
                },
            };
            let lower = target.to_ascii_lowercase();
            if lower.starts_with("http://")
                || lower.starts_with("https://")
                || lower.starts_with("mailto:")
            {
                unsafe {
                    let s = cf_str(target);
                    let url = CFURLCreateWithString(std::ptr::null(), s, std::ptr::null());
                    if !url.is_null() {
                        CGPDFContextSetURLForRect(self.ctx, url, rect);
                        CFRelease(url);
                    }
                    CFRelease(s);
                }
            } else if let Some(frag) = target.strip_prefix('#') {
                let slug = crate::document::slugify_heading(frag);
                if !slug.is_empty() {
                    unsafe {
                        let name = cf_str(&slug);
                        CGPDFContextSetDestinationForRect(self.ctx, name, rect);
                        CFRelease(name);
                    }
                }
            }
        }

        fn tokenize_inline_items(
            &self,
            text: &str,
            size: f64,
            base_bold: bool,
            base_color: Color32,
        ) -> Vec<InlineItem> {
            self.tokenize_inline_items_with_max_w(text, size, base_bold, base_color, self.content_w())
        }

        fn tokenize_inline_items_with_max_w(
            &self,
            text: &str,
            size: f64,
            base_bold: bool,
            base_color: Color32,
            max_w: f64,
        ) -> Vec<InlineItem> {
            let spans = parse_inlines(text, 0);
            let mut items: Vec<InlineItem> = Vec::new();

            let push_text = |out: &mut Vec<InlineItem>,
                             s: &str,
                             bold: bool,
                             italic: bool,
                             mono: bool,
                             strike: bool,
                             highlight: bool,
                             color: Color32,
                             link: Option<String>| {
                if s.is_empty() {
                    return;
                }
                let fs = if mono { size * 0.90 } else { size };
                // Split into wrappable word/CJK units
                let mut buf = String::new();
                for ch in s.chars() {
                    if ch.is_whitespace() {
                        if !buf.is_empty() {
                            let w = self.measure_text(&buf, fs, bold, italic, mono);
                            out.push(InlineItem::Text {
                                text: std::mem::take(&mut buf),
                                w,
                                size: fs,
                                bold,
                                italic,
                                mono,
                                strike,
                                highlight,
                                color,
                                link: link.clone(),
                            });
                        }
                        let sp = ch.to_string();
                        let w = self.measure_text(&sp, fs, bold, italic, mono);
                        out.push(InlineItem::Text {
                            text: sp,
                            w,
                            size: fs,
                            bold,
                            italic,
                            mono,
                            strike,
                            highlight,
                            color,
                            link: link.clone(),
                        });
                    } else if !ch.is_ascii() {
                        if !buf.is_empty() {
                            let w = self.measure_text(&buf, fs, bold, italic, mono);
                            out.push(InlineItem::Text {
                                text: std::mem::take(&mut buf),
                                w,
                                size: fs,
                                bold,
                                italic,
                                mono,
                                strike,
                                highlight,
                                color,
                                link: link.clone(),
                            });
                        }
                        let cs = ch.to_string();
                        let w = self.measure_text(&cs, fs, bold, italic, mono);
                        out.push(InlineItem::Text {
                            text: cs,
                            w,
                            size: fs,
                            bold,
                            italic,
                            mono,
                            strike,
                            highlight,
                            color,
                            link: link.clone(),
                        });
                    } else {
                        buf.push(ch);
                    }
                }
                if !buf.is_empty() {
                    let w = self.measure_text(&buf, fs, bold, italic, mono);
                    out.push(InlineItem::Text {
                        text: buf,
                        w,
                        size: fs,
                        bold,
                        italic,
                        mono,
                        strike,
                        highlight,
                        color,
                        link,
                    });
                }
            };

            let mut cur = 0usize;
            for sp in spans {
                if sp.start > cur {
                    push_text(
                        &mut items,
                        &text[cur..sp.start],
                        base_bold,
                        false,
                        false,
                        false,
                        false,
                        base_color,
                        None,
                    );
                }
                match sp.kind {
                    InlineSpanKind::Bold { inner_start, inner_end } => {
                        push_text(&mut items, &text[inner_start..inner_end], true, false, false, false, false, base_color, None);
                    }
                    InlineSpanKind::Italic { inner_start, inner_end } => {
                        push_text(&mut items, &text[inner_start..inner_end], base_bold, true, false, false, false, base_color, None);
                    }
                    InlineSpanKind::BoldItalic { inner_start, inner_end } => {
                        push_text(&mut items, &text[inner_start..inner_end], true, true, false, false, false, base_color, None);
                    }
                    InlineSpanKind::Strikethrough { inner_start, inner_end } => {
                        push_text(&mut items, &text[inner_start..inner_end], base_bold, false, false, true, false, self.palette.text_muted, None);
                    }
                    InlineSpanKind::Highlight { inner_start, inner_end } => {
                        push_text(&mut items, &text[inner_start..inner_end], base_bold, false, false, false, true, base_color, None);
                    }
                    InlineSpanKind::Comment { .. } => {}
                    InlineSpanKind::FootnoteRef { label, .. } => {
                        let fs = size * 0.72;
                        let tag = format!("[{label}]");
                        let w = self.measure_text(&tag, fs, true, false, false);
                        items.push(InlineItem::Text {
                            text: tag,
                            w,
                            size: fs,
                            bold: true,
                            italic: false,
                            mono: false,
                            strike: false,
                            highlight: false,
                            color: self.palette.accent,
                            link: Some(format!("#fn-{label}")),
                        });
                    }
                    InlineSpanKind::Code { inner_start, inner_end } => {
                        push_text(&mut items, &text[inner_start..inner_end], false, false, true, false, false, self.palette.inline_code, None);
                    }
                    InlineSpanKind::Link { label_start, label_end, url } => {
                        push_text(&mut items, &text[label_start..label_end], base_bold, false, false, false, false, self.palette.link, Some(url));
                    }
                    InlineSpanKind::WikiLink { target, display_start, display_end } => {
                        let link_opt = target.starts_with('#').then_some(target);
                        push_text(&mut items, &text[display_start..display_end], base_bold, false, false, false, false, self.palette.link, link_opt);
                    }
                    InlineSpanKind::Image { alt_start, alt_end, target, is_wiki, width } => {
                        let raw_alt = if alt_end > alt_start && alt_end <= text.len() {
                            text[alt_start..alt_end].trim()
                        } else {
                            ""
                        };
                        let cleaned_alt = if is_wiki {
                            raw_alt.to_string()
                        } else {
                            crate::document::parse_alt_and_width(raw_alt).0
                        };
                        let caption = if !cleaned_alt.is_empty()
                            && !(is_wiki && cleaned_alt == target.trim())
                        {
                            Some(cleaned_alt.clone())
                        } else {
                            None
                        };
                        let resolved = resolve_embed_path(&target, self.source_path, self.vault_root);
                        match resolved {
                            Some(path) if is_image_path(&path) => {
                                let max_draw_w = width
                                    .map(|w| (w as f64 * 0.72).min(max_w).max(8.0))
                                    .unwrap_or(max_w);
                                let body_h = self.page_h - self.margin_top - self.margin_bot;
                                let max_draw_h = if max_w < 200.0 {
                                    (body_h * 0.76).min(180.0)
                                } else {
                                    body_h * 0.76
                                };
                                let loaded = if let Some((cg_img, w_px, h_px)) = try_load_jpeg_passthrough(&path) {
                                    Ok((PdfImageData::Jpeg(OwnedCgImage(cg_img)), w_px, h_px))
                                } else {
                                    decode_image_rgba(&path, 2400).map(|(w_px, h_px, pixels)| {
                                        (
                                            PdfImageData::Rgba { w: w_px, h: h_px, pixels },
                                            w_px as usize,
                                            h_px as usize,
                                        )
                                    })
                                };
                                match loaded {
                                    Ok((data, w_px, h_px)) => {
                                        let aspect = (h_px as f64) / (w_px.max(1) as f64);
                                        let mut draw_w = (w_px as f64 * 0.75).min(max_draw_w);
                                        let mut draw_h = draw_w * aspect;
                                        if draw_h > max_draw_h && draw_h > 0.0 {
                                            let s = max_draw_h / draw_h;
                                            draw_h *= s;
                                            draw_w *= s;
                                        }
                                        let display_break = draw_w > 64.0 || draw_h > 48.0 || caption.is_some();
                                        items.push(InlineItem::Image {
                                            data,
                                            w_pt: draw_w,
                                            h_pt: draw_h,
                                            caption,
                                            display_break,
                                        });
                                    }
                                    Err(e) => {
                                        let msg = if e.contains("Operation not permitted")
                                            || e.contains("Permission denied")
                                        {
                                            format!("[无权读取图片: {target}]")
                                        } else {
                                            format!("[图片加载失败: {target} ({e})]")
                                        };
                                        push_text(
                                            &mut items,
                                            &msg,
                                            false,
                                            true,
                                            false,
                                            false,
                                            false,
                                            self.palette.danger,
                                            None,
                                        );
                                    }
                                }
                            }
                            None if is_image_target(&target) => {
                                push_text(
                                    &mut items,
                                    &format!("[未找到图片: {target}]"),
                                    false,
                                    true,
                                    false,
                                    false,
                                    false,
                                    self.palette.danger,
                                    None,
                                );
                            }
                            _ => {
                                let label = if !raw_alt.is_empty() {
                                    format!("[{raw_alt}]")
                                } else {
                                    format!("[{target}]")
                                };
                                push_text(&mut items, &label, false, true, false, false, false, self.palette.text_secondary, None);
                            }
                        }
                    }
                    InlineSpanKind::Math { inner_start, inner_end } => {
                        let tex = text[inner_start..inner_end].trim();
                        if let Ok(r) = render_math_vector(tex, self.macros, size * 1.02, false, base_color) {
                            items.push(InlineItem::Math(r));
                        } else {
                            push_text(&mut items, &format!("${tex}$"), false, false, true, false, false, self.palette.danger, None);
                        }
                    }
                }
                cur = sp.end;
            }
            if cur < text.len() {
                push_text(&mut items, &text[cur..], base_bold, false, false, false, false, base_color, None);
            }
            items
        }

        fn wrap_inline_items(&self, items: Vec<InlineItem>, max_w: f64, base_size: f64) -> Vec<WrappedLine> {
            let mut lines: Vec<WrappedLine> = Vec::new();
            let mut cur: Vec<InlineItem> = Vec::new();
            let mut cur_w = 0.0f64;
            let mut after_display_break = false;

            for item in items {
                let is_display_break = matches!(&item, InlineItem::Image { display_break: true, .. });
                let iw = item.width();
                if is_display_break {
                    if !cur.is_empty() {
                        while matches!(cur.last(), Some(InlineItem::Text { text, .. }) if text.trim().is_empty()) {
                            if let Some(removed) = cur.pop() {
                                cur_w -= removed.width();
                            }
                        }
                        if !cur.is_empty() {
                            lines.push(build_wrapped_line(cur, cur_w, base_size));
                        }
                        cur = Vec::new();
                        cur_w = 0.0;
                    }
                    lines.push(build_wrapped_line(vec![item], iw, base_size));
                    after_display_break = true;
                    continue;
                }
                let is_space = matches!(&item, InlineItem::Text { text, .. } if text.trim().is_empty());
                if after_display_break && is_space {
                    continue;
                }
                after_display_break = false;
                if !cur.is_empty() && cur_w + iw > max_w && !is_space {
                    // Trim trailing spaces
                    while matches!(cur.last(), Some(InlineItem::Text { text, .. }) if text.trim().is_empty()) {
                        if let Some(removed) = cur.pop() {
                            cur_w -= removed.width();
                        }
                    }
                    lines.push(build_wrapped_line(cur, cur_w, base_size));
                    cur = Vec::new();
                    cur_w = 0.0;
                    if is_space {
                        continue;
                    }
                }
                cur_w += iw;
                cur.push(item);
            }
            if !cur.is_empty() {
                lines.push(build_wrapped_line(cur, cur_w, base_size));
            }
            if lines.is_empty() {
                lines.push(WrappedLine {
                    items: Vec::new(),
                    width: 0.0,
                    ascent: base_size * 0.92,
                    descent: base_size * 0.30,
                });
            }
            lines
        }

        #[allow(clippy::too_many_arguments)]
        fn draw_wrapped_lines(
            &mut self,
            lines: &[WrappedLine],
            x: f64,
            max_w: f64,
            align: TableAlign,
            line_gap: f64,
            paginate: bool,
        ) {
            for wl in lines {
                let h = wl.ascent + wl.descent + line_gap;
                if paginate {
                    self.ensure_space(h + 4.0);
                }
                let start_x = match align {
                    TableAlign::Left => x,
                    TableAlign::Center => x + (max_w - wl.width).max(0.0) * 0.5,
                    TableAlign::Right => x + (max_w - wl.width).max(0.0),
                };
                let baseline_y = self.y + wl.ascent;
                let mut cx = start_x;
                for item in &wl.items {
                    match item {
                        InlineItem::Text {
                            text,
                            w,
                            size,
                            bold,
                            italic,
                            mono,
                            strike,
                            highlight,
                            color,
                            link,
                        } => {
                            if *highlight {
                                self.fill_rect(
                                    cx,
                                    baseline_y - size * 0.92,
                                    *w,
                                    size * 1.24,
                                    Color32::from_rgba_unmultiplied(255, 224, 92, 128),
                                );
                            }
                            if *mono && !text.trim().is_empty() {
                                self.fill_stroke_round_rect(
                                    cx - 1.2,
                                    baseline_y - size * 0.88,
                                    *w + 2.4,
                                    size * 1.22,
                                    2.2,
                                    Some(self.palette.bg_code),
                                    None,
                                    false,
                                );
                            }
                            self.draw_text_run(cx, baseline_y, text, *size, *color, *bold, *italic, *mono);
                            if *strike {
                                self.stroke_line(
                                    cx,
                                    baseline_y - size * 0.30,
                                    cx + *w,
                                    baseline_y - size * 0.30,
                                    *color,
                                    0.7,
                                    false,
                                );
                            }
                            if let Some(url) = link {
                                self.stroke_line(
                                    cx,
                                    baseline_y + 1.5,
                                    cx + *w,
                                    baseline_y + 1.5,
                                    Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 140),
                                    0.5,
                                    false,
                                );
                                self.add_link_annotation(
                                    cx,
                                    baseline_y - size,
                                    *w,
                                    size * 1.3,
                                    url,
                                );
                            }
                            cx += *w;
                        }
                        InlineItem::Math(m) => {
                            let img_top = baseline_y + m.depth_pt - m.h_pt;
                            self.draw_math_vector(cx, img_top, m);
                            cx += m.w_pt;
                        }
                        InlineItem::Image {
                            data,
                            w_pt,
                            h_pt,
                            caption,
                            display_break,
                        } => {
                            let ix = if *display_break {
                                x + (max_w - *w_pt).max(0.0) * 0.5
                            } else {
                                cx
                            };
                            let y_top = if *display_break {
                                self.y + 3.0
                            } else {
                                baseline_y - *h_pt * 0.85
                            };
                            match data {
                                PdfImageData::Jpeg(cg) => {
                                    self.draw_cg_image(ix, y_top, *w_pt, *h_pt, cg.0);
                                }
                                PdfImageData::Rgba { w, h, pixels } => {
                                    self.draw_rgba_image(ix, y_top, *w_pt, *h_pt, *w, *h, pixels);
                                }
                            }
                            self.stroke_rect(ix, y_top, *w_pt, *h_pt, self.palette.border, 0.5, false);
                            if *display_break {
                                if let Some(cap) = caption {
                                    let tw = self.measure_text(cap, 8.5, false, true, false);
                                    self.draw_text_run(
                                        x + (max_w - tw).max(0.0) * 0.5,
                                        y_top + *h_pt + 11.0,
                                        cap,
                                        8.5,
                                        self.palette.text_muted,
                                        false,
                                        true,
                                        false,
                                    );
                                }
                            }
                            cx += *w_pt;
                        }
                    }
                }
                self.y += h;
            }
        }

        fn emit_doc(&mut self, doc: &Document) {
            self.begin_page();
            let content_w = self.content_w();
            for block in &doc.blocks {
                match &block.kind {
                    BlockKind::Empty => {
                        self.y += self.base_fs * 0.45;
                    }
                    BlockKind::Frontmatter { .. } => {
                        // Omit YAML frontmatter metadata block from exported PDF body.
                    }
                    BlockKind::FootnoteDef { label, marker_len } => {
                        let raw = doc.slice_string(block.byte_start, block.byte_end);
                        let body = raw.get(*marker_len..).unwrap_or(&raw).trim();
                        let fn_fs = (self.base_fs * 0.88).max(7.5);
                        self.register_anchor(&format!("fn-{label}"), self.y);
                        let prefix = format!("[{label}] ");
                        let prefix_w = self.measure_text(&prefix, fn_fs, true, false, false);
                        let items = self.tokenize_inline_items_with_max_w(
                            body,
                            fn_fs,
                            false,
                            self.palette.text_secondary,
                            (content_w - prefix_w).max(80.0),
                        );
                        let lines = self.wrap_inline_items(items, (content_w - prefix_w).max(80.0), fn_fs);
                        let first_h = lines.first().map(|l| l.ascent + l.descent + 3.5).unwrap_or(12.0);
                        self.ensure_space(first_h + 2.0);
                        let base_y = self.y + lines.first().map(|l| l.ascent).unwrap_or(fn_fs * 0.9);
                        self.draw_text_run(self.margin_x, base_y, &prefix, fn_fs, self.palette.accent, true, false, false);
                        self.draw_wrapped_lines(&lines, self.margin_x + prefix_w, (content_w - prefix_w).max(80.0), TableAlign::Left, 3.5, true);
                        self.y += 1.5;
                    }
                    BlockKind::HorizontalRule => {
                        self.ensure_space(18.0);
                        self.y += 7.0;
                        self.stroke_line(
                            self.margin_x,
                            self.y,
                            self.margin_x + content_w,
                            self.y,
                            self.palette.border_strong,
                            0.8,
                            false,
                        );
                        self.y += 11.0;
                    }
                    BlockKind::Heading { level, marker_len } => {
                        let raw = doc.slice_string(block.byte_start, block.byte_end);
                        let text = raw.get(*marker_len..).unwrap_or(&raw).trim();
                        let scale = match level {
                            1 => 1.95,
                            2 => 1.48,
                            3 => 1.24,
                            4 => 1.12,
                            _ => 1.02,
                        };
                        let h_fs = self.base_fs * scale;
                        let top_gap = match level {
                            1 => 14.0,
                            2 => 12.0,
                            3 => 9.0,
                            _ => 7.0,
                        };
                        let items = self.tokenize_inline_items(text, h_fs, true, self.palette.heading);
                        let lines = self.wrap_inline_items(items, content_w, h_fs);
                        let block_h: f64 = lines.iter().map(|l| l.ascent + l.descent + 4.0).sum();
                        // Prevent orphan headings at page bottom
                        self.ensure_space(top_gap + block_h + 96.0);
                        if self.y > self.margin_top + 1.0 {
                            self.y += top_gap;
                        }
                        let slug = crate::document::slugify_heading(text);
                        self.register_anchor(&slug, self.y);
                        self.draw_wrapped_lines(&lines, self.margin_x, content_w, TableAlign::Left, 4.0, true);
                        if *level == 1 {
                            self.stroke_line(
                                self.margin_x,
                                self.y + 1.0,
                                self.margin_x + content_w,
                                self.y + 1.0,
                                self.palette.border_strong,
                                0.9,
                                false,
                            );
                            self.y += 8.0;
                        } else {
                            self.y += 4.5;
                        }
                    }
                    BlockKind::Paragraph => {
                        let text = doc.slice_string(block.byte_start, block.byte_end);
                        let items = self.tokenize_inline_items(&text, self.base_fs, false, self.palette.text_primary);
                        let lines = self.wrap_inline_items(items, content_w, self.base_fs);
                        self.draw_wrapped_lines(&lines, self.margin_x, content_w, TableAlign::Left, 4.8, true);
                        self.y += 3.5;
                    }
                    BlockKind::Quote { marker_len } => {
                        let raw = doc.slice_string(block.byte_start, block.byte_end);
                        let text = raw.get(*marker_len..).unwrap_or(&raw);
                        let items = self.tokenize_inline_items_with_max_w(
                            text,
                            self.base_fs,
                            false,
                            self.palette.text_secondary,
                            content_w - 18.0,
                        );
                        let lines = self.wrap_inline_items(items, content_w - 18.0, self.base_fs);
                        let h: f64 = lines.iter().map(|l| l.ascent + l.descent + 4.0).sum::<f64>() + 8.0;
                        self.ensure_space(h.min(self.page_h * 0.4));
                        let start_y = self.y;
                        self.fill_rect(self.margin_x, start_y, content_w, h, self.palette.bg_quote);
                        self.fill_rect(self.margin_x, start_y, 2.8, h, self.palette.quote_bar);
                        self.y += 4.0;
                        self.draw_wrapped_lines(&lines, self.margin_x + 12.0, content_w - 18.0, TableAlign::Left, 4.0, false);
                        self.y = start_y + h + 4.0;
                    }
                    BlockKind::ListItem { indent, marker_len, ordered, task } => {
                        let raw = doc.slice_string(block.byte_start, block.byte_end);
                        let extra = (*indent as f64) * 7.5;
                        let x_marker = self.margin_x + extra + 4.0;
                        let x_text = self.margin_x + extra + 18.0;
                        let marker = raw.get(*indent..(*indent + *marker_len).min(raw.len())).unwrap_or("").trim();
                        let text = raw.get((*indent + *marker_len).min(raw.len())..).unwrap_or("");
                        let item_color = if task == &Some(true) {
                            self.palette.text_muted
                        } else {
                            self.palette.text_primary
                        };
                        let items = self.tokenize_inline_items_with_max_w(
                            text,
                            self.base_fs,
                            false,
                            item_color,
                            (content_w - extra - 18.0).max(80.0),
                        );
                        let lines = self.wrap_inline_items(items, (content_w - extra - 18.0).max(80.0), self.base_fs);
                        let first_h = lines.first().map(|l| l.ascent + l.descent + 4.5).unwrap_or(14.0);
                        self.ensure_space(first_h + 2.0);
                        let base_y = self.y + lines.first().map(|l| l.ascent).unwrap_or(self.base_fs * 0.9);
                        if let Some(checked) = task {
                            let sz = self.base_fs * 0.82;
                            let bx = x_marker;
                            let by = base_y - sz * 0.88;
                            self.fill_stroke_round_rect(
                                bx,
                                by,
                                sz,
                                sz,
                                1.8,
                                if *checked { Some(self.palette.accent) } else { None },
                                Some((if *checked { self.palette.accent } else { self.palette.text_muted }, 0.8)),
                                false,
                            );
                            if *checked {
                                self.stroke_line(bx + sz * 0.22, by + sz * 0.52, bx + sz * 0.44, by + sz * 0.74, Color32::WHITE, 1.1, false);
                                self.stroke_line(bx + sz * 0.44, by + sz * 0.74, bx + sz * 0.80, by + sz * 0.28, Color32::WHITE, 1.1, false);
                            }
                        } else if *ordered {
                            self.draw_text_run(x_marker, base_y, marker, self.base_fs * 0.95, self.palette.text_secondary, false, false, false);
                        } else {
                            self.draw_text_run(x_marker + 2.0, base_y, "•", self.base_fs, self.palette.text_secondary, true, false, false);
                        }
                        self.draw_wrapped_lines(&lines, x_text, (content_w - extra - 18.0).max(80.0), TableAlign::Left, 4.2, true);
                        self.y += 1.5;
                    }
                    BlockKind::MathBlock { tex, .. } => {
                        self.emit_display_math(tex, self.margin_x, content_w);
                    }
                    BlockKind::CodeBlock { lang, .. } => {
                        let mut code_lines = Vec::new();
                        for li in (block.start_line + 1)..block.end_line {
                            if li + 1 == block.end_line {
                                let l = doc.rope.line(li).to_string();
                                if l.trim_start().starts_with("```") {
                                    break;
                                }
                            }
                            let l = doc.rope.line(li).to_string();
                            code_lines.push(l.strip_suffix('\n').unwrap_or(&l).to_string());
                        }
                        let code = code_lines.join("\n");
                        if is_mermaid_lang(lang) {
                            self.emit_mermaid(&code, self.margin_x, content_w);
                        } else {
                            self.emit_code_block(lang, &code, self.margin_x, content_w);
                        }
                    }
                    BlockKind::Table { headers, alignments, rows } => {
                        self.emit_table(headers, alignments, rows, self.margin_x, content_w);
                    }
                    BlockKind::Callout { callout_type, title, .. } => {
                        let body = parse_callout_body(doc, block);
                        self.emit_callout(callout_type, title, &body, content_w);
                    }
                    BlockKind::Embed { target, alt, width, page, .. } => {
                        self.emit_embed(target, alt, *width, *page, content_w);
                    }
                }
            }
            self.end_page();
        }

        fn emit_display_math(&mut self, tex: &str, x: f64, width: f64) {
            if tex.trim().is_empty() {
                return;
            }
            match render_math_vector(tex, self.macros, self.base_fs * 1.15, true, self.palette.text_primary) {
                Ok(mut m) => {
                    let scale = if m.w_pt > width - 16.0 && m.w_pt > 1.0 {
                        (width - 16.0) / m.w_pt
                    } else {
                        1.0
                    };
                    if scale != 1.0 {
                        m.scale_by(scale);
                    }
                    let total_h = m.h_pt + 14.0;
                    self.ensure_space(total_h);
                    let dx = x + (width - m.w_pt) * 0.5;
                    self.draw_math_vector(dx, self.y + 6.0, &m);
                    self.y += total_h;
                }
                Err(e) => {
                    let msg = format!("[LaTeX 渲染错误: {e}] {tex}");
                    self.emit_code_block("tex", &msg, x, width);
                }
            }
        }

        fn emit_mermaid(&mut self, code: &str, x: f64, width: f64) {
            let diagram = layout_mermaid(code, width as f32, &self.palette);
            if let Some(err) = &diagram.error {
                self.emit_code_block("mermaid", &format!("% {err}\n{code}"), x, width);
                return;
            }
            let scale = if (diagram.width as f64) > width - 16.0 && diagram.width > 1.0 {
                ((width - 16.0) / diagram.width as f64).clamp(0.35, 1.0)
            } else {
                1.0
            };
            let draw_w = diagram.width as f64 * scale;
            let draw_h = diagram.height as f64 * scale;
            let card_h = draw_h + 22.0;
            self.ensure_space(card_h.min(self.page_h - self.margin_top - self.margin_bot));
            self.fill_stroke_round_rect(
                x,
                self.y,
                width,
                card_h,
                6.0,
                Some(Color32::from_rgb(0xFA, 0xFA, 0xF8)),
                Some((self.palette.border, 0.7)),
                false,
            );
            let ox = x + (width - draw_w) * 0.5;
            let oy = self.y + 11.0;

            for prim in &diagram.primitives {
                match prim {
                    DiagramPrimitive::FilledRect { rect, radius, fill, stroke, dashed } => {
                        let rx = ox + rect.min.x as f64 * scale;
                        let ry = oy + rect.min.y as f64 * scale;
                        let rw = rect.width() as f64 * scale;
                        let rh = rect.height() as f64 * scale;
                        self.fill_stroke_round_rect(
                            rx,
                            ry,
                            rw,
                            rh,
                            *radius as f64 * scale,
                            (*fill != Color32::TRANSPARENT).then_some(*fill),
                            stroke.map(|(sc, sw)| (sc, sw as f64 * scale)),
                            *dashed,
                        );
                    }
                    DiagramPrimitive::FilledPolygon { points, fill, stroke, stroke_w } => {
                        if points.len() < 3 {
                            continue;
                        }
                        if *fill != Color32::TRANSPARENT {
                            let (r, g, b, a) = rgba_f64(*fill);
                            unsafe {
                                CGContextSetRGBFillColor(self.ctx, r, g, b, a);
                                CGContextBeginPath(self.ctx);
                                CGContextMoveToPoint(self.ctx, ox + points[0].x as f64 * scale, self.cg_y(oy + points[0].y as f64 * scale));
                                for p in &points[1..] {
                                    CGContextAddLineToPoint(self.ctx, ox + p.x as f64 * scale, self.cg_y(oy + p.y as f64 * scale));
                                }
                                CGContextClosePath(self.ctx);
                                CGContextFillPath(self.ctx);
                            }
                        }
                        if *stroke != Color32::TRANSPARENT && *stroke_w > 0.0 {
                            let (r, g, b, a) = rgba_f64(*stroke);
                            unsafe {
                                CGContextSetRGBStrokeColor(self.ctx, r, g, b, a);
                                CGContextSetLineWidth(self.ctx, (*stroke_w as f64 * scale).max(0.6));
                                CGContextBeginPath(self.ctx);
                                CGContextMoveToPoint(self.ctx, ox + points[0].x as f64 * scale, self.cg_y(oy + points[0].y as f64 * scale));
                                for p in &points[1..] {
                                    CGContextAddLineToPoint(self.ctx, ox + p.x as f64 * scale, self.cg_y(oy + p.y as f64 * scale));
                                }
                                CGContextClosePath(self.ctx);
                                CGContextStrokePath(self.ctx);
                            }
                        }
                    }
                    DiagramPrimitive::FilledCircle { center, radius, fill, stroke } => {
                        let cx = ox + center.x as f64 * scale;
                        let cy = self.cg_y(oy + center.y as f64 * scale);
                        let rad = (*radius as f64 * scale).max(1.0);
                        let rect = CGRect {
                            origin: CGPoint { x: cx - rad, y: cy - rad },
                            size: CGSize { width: rad * 2.0, height: rad * 2.0 },
                        };
                        if *fill != Color32::TRANSPARENT {
                            let (r, g, b, a) = rgba_f64(*fill);
                            unsafe {
                                CGContextSetRGBFillColor(self.ctx, r, g, b, a);
                                CGContextBeginPath(self.ctx);
                                CGContextAddEllipseInRect(self.ctx, rect);
                                CGContextFillPath(self.ctx);
                            }
                        }
                        if let Some((sc, sw)) = stroke {
                            let (r, g, b, a) = rgba_f64(*sc);
                            unsafe {
                                CGContextSetRGBStrokeColor(self.ctx, r, g, b, a);
                                CGContextSetLineWidth(self.ctx, (*sw as f64 * scale).max(0.6));
                                CGContextBeginPath(self.ctx);
                                CGContextAddEllipseInRect(self.ctx, rect);
                                CGContextStrokePath(self.ctx);
                            }
                        }
                    }
                    DiagramPrimitive::Polyline { points, color, width: lw, dashed } => {
                        if points.len() < 2 {
                            continue;
                        }
                        let (r, g, b, a) = rgba_f64(*color);
                        unsafe {
                            CGContextSaveGState(self.ctx);
                            CGContextSetRGBStrokeColor(self.ctx, r, g, b, a);
                            CGContextSetLineWidth(self.ctx, (*lw as f64 * scale).max(0.7));
                            CGContextSetLineJoin(self.ctx, K_CG_LINE_JOIN_ROUND);
                            CGContextSetLineCap(self.ctx, K_CG_LINE_CAP_ROUND);
                            if *dashed {
                                let pat = [4.0f64, 3.0f64];
                                CGContextSetLineDash(self.ctx, 0.0, pat.as_ptr(), pat.len());
                            }
                            CGContextBeginPath(self.ctx);
                            CGContextMoveToPoint(self.ctx, ox + points[0].x as f64 * scale, self.cg_y(oy + points[0].y as f64 * scale));
                            for p in &points[1..] {
                                CGContextAddLineToPoint(self.ctx, ox + p.x as f64 * scale, self.cg_y(oy + p.y as f64 * scale));
                            }
                            CGContextStrokePath(self.ctx);
                            CGContextRestoreGState(self.ctx);
                        }
                    }
                    DiagramPrimitive::Line { a, b, color, width: lw, dashed } => {
                        self.stroke_line(
                            ox + a.x as f64 * scale,
                            oy + a.y as f64 * scale,
                            ox + b.x as f64 * scale,
                            oy + b.y as f64 * scale,
                            *color,
                            (*lw as f64 * scale).max(0.7),
                            *dashed,
                        );
                    }
                    DiagramPrimitive::Text { pos, text, size, color, bold, centered } => {
                        let fs = (*size as f64 * scale).max(6.5);
                        let (line, tw, asc, desc) = self.make_ct_line(text, fs, *color, *bold, false, false);
                        let tx = if *centered {
                            ox + pos.x as f64 * scale - tw * 0.5
                        } else {
                            ox + pos.x as f64 * scale
                        };
                        let baseline_y = oy + pos.y as f64 * scale + (asc - desc) * 0.5;
                        unsafe {
                            CGContextSaveGState(self.ctx);
                            CGContextSetTextMatrix(
                                self.ctx,
                                CGAffineTransform { a: 1.0, b: 0.0, c: 0.0, d: 1.0, tx: 0.0, ty: 0.0 },
                            );
                            CGContextSetTextPosition(self.ctx, tx, self.cg_y(baseline_y));
                            CTLineDraw(line, self.ctx);
                            CGContextRestoreGState(self.ctx);
                            CFRelease(line);
                        }
                    }
                }
            }
            self.y += card_h + 10.0;
        }

        fn emit_code_block(&mut self, lang: &str, code: &str, x: f64, width: f64) {
            let code_theme = self.palette.code_theme();
            let lines_text: Vec<&str> = code.split('\n').collect();
            let hl_lines = highlight_code_lines(code, lang);
            let mono_fs = (self.base_fs * 0.80).max(7.8);
            let line_h = mono_fs * 1.48;
            let pad_x = 11.0;
            let pad_y = 9.0;
            let full_h = lines_text.len() as f64 * line_h + pad_y * 2.0 + if !lang.is_empty() { 10.0 } else { 0.0 };

            // Keep short code blocks together; split long ones across pages cleanly
            if full_h <= self.page_h - self.margin_top - self.margin_bot {
                self.ensure_space(full_h + 6.0);
            }

            let mut idx = 0usize;
            let mut first_chunk = true;
            while idx < lines_text.len() {
                let header_extra = if first_chunk && !lang.is_empty() { 10.0 } else { 0.0 };
                let avail_lines = (((self.remaining() - pad_y * 2.0 - header_extra) / line_h).floor() as usize).max(1);
                if self.remaining() < line_h * 2.0 + pad_y * 2.0 && self.y > self.margin_top + 1.0 {
                    self.begin_page();
                    continue;
                }
                let take = (lines_text.len() - idx).min(avail_lines);
                let chunk_h = take as f64 * line_h + pad_y * 2.0 + header_extra;
                self.fill_stroke_round_rect(
                    x,
                    self.y,
                    width,
                    chunk_h,
                    5.0,
                    Some(self.palette.bg_code),
                    Some((self.palette.border, 0.6)),
                    false,
                );
                if first_chunk && !lang.is_empty() {
                    let lw = self.measure_text(lang, 7.2, true, false, true);
                    self.draw_text_run(
                        x + width - pad_x - lw,
                        self.y + 11.0,
                        lang,
                        7.2,
                        self.palette.text_muted,
                        true,
                        false,
                        true,
                    );
                }
                let mut ly = self.y + pad_y + header_extra + mono_fs * 0.92;
                for row in idx..idx + take {
                    let line_s = lines_text[row];
                    let spans = hl_lines.get(row).map(|v| v.as_slice()).unwrap_or(&[]);
                    let mut cx = x + pad_x;
                    let mut byte_cur = 0usize;
                    let max_x = x + width - pad_x;
                    for sp in spans {
                        if sp.start > byte_cur {
                            let seg = &line_s[byte_cur..sp.start];
                            if cx < max_x {
                                cx += self.draw_text_run(cx, ly, seg, mono_fs, code_theme.plain, false, false, true);
                            }
                        }
                        let seg = &line_s[sp.start..sp.end];
                        if cx < max_x {
                            cx += self.draw_text_run(cx, ly, seg, mono_fs, sp.kind.color(&code_theme), false, false, true);
                        }
                        byte_cur = sp.end;
                    }
                    if byte_cur < line_s.len() && cx < max_x {
                        self.draw_text_run(cx, ly, &line_s[byte_cur..], mono_fs, code_theme.plain, false, false, true);
                    }
                    ly += line_h;
                }
                self.y += chunk_h + 7.0;
                idx += take;
                first_chunk = false;
            }
        }

        fn emit_table(
            &mut self,
            headers: &[String],
            alignments: &[TableAlign],
            rows: &[Vec<String>],
            x: f64,
            width: f64,
        ) {
            let num_cols = headers.len().max(1);
            let cell_fs = (self.base_fs * 0.90).max(8.0);
            let pad_x = 7.0;
            let pad_y = 5.5;
            let col_w = width / num_cols as f64;

            let layout_row = |pw: &PdfWriter, cells: &[String], bold: bool| -> (Vec<Vec<WrappedLine>>, f64) {
                let mut cell_lines = Vec::with_capacity(num_cols);
                let mut max_h = cell_fs * 1.4;
                for c in 0..num_cols {
                    let txt = cells.get(c).map(|s| s.as_str()).unwrap_or("");
                    let color = if bold { pw.palette.heading } else { pw.palette.text_primary };
                    let items = pw.tokenize_inline_items_with_max_w(
                        txt,
                        cell_fs,
                        bold,
                        color,
                        (col_w - pad_x * 2.0).max(20.0),
                    );
                    let wrapped = pw.wrap_inline_items(items, (col_w - pad_x * 2.0).max(20.0), cell_fs);
                    let h: f64 = wrapped.iter().map(|l| l.ascent + l.descent + 3.0).sum();
                    max_h = max_h.max(h);
                    cell_lines.push(wrapped);
                }
                (cell_lines, max_h + pad_y * 2.0)
            };

            let (hdr_lines, hdr_h) = layout_row(self, headers, true);
            let draw_header = |pw: &mut PdfWriter| {
                let y0 = pw.y;
                pw.fill_rect(x, y0, width, hdr_h, Color32::from_rgb(0xEE, 0xEC, 0xE6));
                pw.stroke_line(x, y0, x + width, y0, pw.palette.border_strong, 1.0, false);
                pw.stroke_line(x, y0 + hdr_h, x + width, y0 + hdr_h, pw.palette.border_strong, 0.9, false);
                for c in 0..num_cols {
                    let align = alignments.get(c).copied().unwrap_or(TableAlign::Left);
                    pw.y = y0 + pad_y;
                    pw.draw_wrapped_lines(&hdr_lines[c], x + c as f64 * col_w + pad_x, col_w - pad_x * 2.0, align, 3.0, false);
                }
                pw.y = y0 + hdr_h;
            };

            self.ensure_space(hdr_h + 26.0);
            draw_header(self);

            for (ri, row) in rows.iter().enumerate() {
                let (row_lines, row_h) = layout_row(self, row, false);
                if self.remaining() < row_h + 4.0 && self.y > self.margin_top + 1.0 {
                    self.begin_page();
                    draw_header(self);
                }
                let y0 = self.y;
                if ri % 2 == 1 {
                    self.fill_rect(x, y0, width, row_h, Color32::from_rgba_unmultiplied(0x1C, 0x1B, 0x19, 7));
                }
                for c in 0..num_cols {
                    let align = alignments.get(c).copied().unwrap_or(TableAlign::Left);
                    self.y = y0 + pad_y;
                    self.draw_wrapped_lines(&row_lines[c], x + c as f64 * col_w + pad_x, col_w - pad_x * 2.0, align, 3.0, false);
                }
                let rule_color = if ri + 1 == rows.len() {
                    self.palette.border_strong
                } else {
                    self.palette.border
                };
                self.stroke_line(x, y0 + row_h, x + width, y0 + row_h, rule_color, if ri + 1 == rows.len() { 1.0 } else { 0.5 }, false);
                self.y = y0 + row_h;
            }
            self.y += 10.0;
        }

        fn emit_callout(&mut self, callout_type: &str, title: &str, body: &[CalloutBodyItem], width: f64) {
            let style = self.palette.callout_style(callout_type);
            let display_title = if title.is_empty() {
                style.default_title.clone()
            } else {
                format!("{} · {title}", style.default_title)
            };

            let x = self.margin_x;
            let inner_x = x + 14.0;
            let inner_w = width - 24.0;
            let header_h = 22.0;

            // Pre-estimate height so short theorems/definitions never split awkwardly across pages
            let mut est_h = header_h + 14.0;
            for item in body {
                est_h += match item {
                    CalloutBodyItem::Paragraph(_) | CalloutBodyItem::ListItem { .. } => self.base_fs * 1.55,
                    CalloutBodyItem::MathBlock(_) => 40.0,
                    CalloutBodyItem::CodeBlock { code, .. } => code.lines().count() as f64 * 11.0 + 18.0,
                    CalloutBodyItem::Spacer => 6.0,
                };
            }
            if est_h < self.page_h - self.margin_top - self.margin_bot {
                self.ensure_space(est_h + 4.0);
            } else {
                self.ensure_space(header_h + 36.0);
            }

            let mut pre_wrapped: Vec<(CalloutRenderItem, f64)> = Vec::new();
            let mut total_body_h = 0.0f64;
            for item in body {
                match item {
                    CalloutBodyItem::Spacer => {
                        let h = 5.0;
                        pre_wrapped.push((CalloutRenderItem::Spacer, h));
                        total_body_h += h;
                    }
                    CalloutBodyItem::Paragraph(t) => {
                        let items = self.tokenize_inline_items_with_max_w(
                            t,
                            self.base_fs * 0.96,
                            false,
                            self.palette.text_primary,
                            inner_w,
                        );
                        let lines = self.wrap_inline_items(items, inner_w, self.base_fs * 0.96);
                        let h: f64 = lines.iter().map(|l| l.ascent + l.descent + 4.0).sum();
                        pre_wrapped.push((CalloutRenderItem::Lines(lines), h + 1.5));
                        total_body_h += h + 1.5;
                    }
                    CalloutBodyItem::ListItem { ordered, marker, text, task } => {
                        let items = self.tokenize_inline_items_with_max_w(
                            text,
                            self.base_fs * 0.96,
                            false,
                            if *task == Some(true) { self.palette.text_muted } else { self.palette.text_primary },
                            (inner_w - 14.0).max(40.0),
                        );
                        let lines = self.wrap_inline_items(items, (inner_w - 14.0).max(40.0), self.base_fs * 0.96);
                        let h: f64 = lines.iter().map(|l| l.ascent + l.descent + 4.0).sum();
                        pre_wrapped.push((CalloutRenderItem::List { ordered: *ordered, marker: marker.clone(), lines, task: *task }, h + 1.5));
                        total_body_h += h + 1.5;
                    }
                    CalloutBodyItem::MathBlock(tex) => {
                        if let Ok(mut m) = render_math_vector(tex, self.macros, self.base_fs * 1.08, true, self.palette.text_primary) {
                            let s = if m.w_pt > inner_w - 8.0 && m.w_pt > 1.0 { (inner_w - 8.0) / m.w_pt } else { 1.0 };
                            if s != 1.0 {
                                m.scale_by(s);
                            }
                            let h = m.h_pt + 10.0;
                            pre_wrapped.push((CalloutRenderItem::Math(m), h));
                            total_body_h += h;
                        }
                    }
                    CalloutBodyItem::CodeBlock { lang, code } => {
                        let h = code.lines().count().max(1) as f64 * (self.base_fs * 0.78 * 1.45) + 18.0;
                        pre_wrapped.push((CalloutRenderItem::Code { lang: lang.clone(), code: code.clone() }, h));
                        total_body_h += h;
                    }
                }
            }
            if style.is_proof {
                total_body_h += 8.0;
            }
            let card_h = header_h + 10.0 + total_body_h;

            self.ensure_space(card_h.min(self.page_h - self.margin_top - self.margin_bot));
            let card_y = self.y;
            self.fill_stroke_round_rect(
                x,
                card_y,
                width,
                card_h,
                5.0,
                Some(style.bg),
                None,
                false,
            );
            self.fill_rect(x + 0.6, card_y + 0.6, width - 1.2, header_h - 0.6, style.header_bg);
            self.fill_rect(x, card_y + 1.0, 3.2, card_h - 2.0, style.accent);
            self.fill_stroke_round_rect(
                x,
                card_y,
                width,
                card_h,
                5.0,
                None,
                Some((style.border, 0.7)),
                false,
            );
            self.draw_text_run(
                inner_x,
                card_y + header_h * 0.68,
                &display_title,
                self.base_fs * 0.98,
                style.accent,
                true,
                false,
                false,
            );

            self.y = card_y + header_h + 5.0;
            for (ci, h) in pre_wrapped {
                match ci {
                    CalloutRenderItem::Spacer => {
                        self.y += h;
                    }
                    CalloutRenderItem::Lines(lines) => {
                        self.draw_wrapped_lines(&lines, inner_x, inner_w, TableAlign::Left, 4.0, false);
                        self.y += 1.5;
                    }
                    CalloutRenderItem::List { ordered, marker, lines, task } => {
                        let base_y = self.y + lines.first().map(|l| l.ascent).unwrap_or(self.base_fs * 0.85);
                        if let Some(checked) = task {
                            let sz = self.base_fs * 0.78;
                            let by = base_y - sz * 0.88;
                            self.fill_stroke_round_rect(
                                inner_x,
                                by,
                                sz,
                                sz,
                                1.6,
                                if checked { Some(style.accent) } else { None },
                                Some((if checked { style.accent } else { self.palette.text_muted }, 0.8)),
                                false,
                            );
                            if checked {
                                self.stroke_line(inner_x + sz * 0.22, by + sz * 0.52, inner_x + sz * 0.44, by + sz * 0.74, Color32::WHITE, 1.0, false);
                                self.stroke_line(inner_x + sz * 0.44, by + sz * 0.74, inner_x + sz * 0.80, by + sz * 0.28, Color32::WHITE, 1.0, false);
                            }
                        } else if ordered {
                            self.draw_text_run(inner_x, base_y, &marker, self.base_fs * 0.90, style.accent, true, false, false);
                        } else {
                            self.draw_text_run(inner_x + 2.0, base_y, "•", self.base_fs * 0.95, style.accent, true, false, false);
                        }
                        self.draw_wrapped_lines(&lines, inner_x + 14.0, inner_w - 14.0, TableAlign::Left, 4.0, false);
                        self.y += 1.5;
                    }
                    CalloutRenderItem::Math(m) => {
                        let dx = inner_x + (inner_w - m.w_pt) * 0.5;
                        self.draw_math_vector(dx, self.y + 5.0, &m);
                        self.y += h;
                    }
                    CalloutRenderItem::Code { lang, code } => {
                        self.emit_code_block(&lang, &code, inner_x, inner_w);
                    }
                }
            }
            if style.is_proof {
                self.draw_text_run(
                    x + width - 20.0,
                    card_y + card_h - 6.0,
                    "∎",
                    self.base_fs,
                    style.accent,
                    false,
                    false,
                    false,
                );
            }
            self.y = card_y + card_h + 9.0;
        }

        fn emit_embed(
            &mut self,
            target: &str,
            alt: &str,
            width_opt: Option<f32>,
            page_opt: Option<usize>,
            content_w: f64,
        ) {
            let Some(resolved) = resolve_embed_path(target, self.source_path, self.vault_root) else {
                let msg = format!("[未找到嵌入资源: {target}]");
                let items = self.tokenize_inline_items(&msg, self.base_fs * 0.9, false, self.palette.danger);
                let lines = self.wrap_inline_items(items, content_w, self.base_fs * 0.9);
                self.draw_wrapped_lines(&lines, self.margin_x, content_w, TableAlign::Left, 3.0, true);
                return;
            };
            let max_draw_w = width_opt
                .map(|w| (w as f64 * 0.72).clamp(60.0, content_w))
                .unwrap_or(content_w);

            if is_image_path(&resolved) {
                let caption = if !alt.is_empty() {
                    alt.to_string()
                } else {
                    resolved.file_name().and_then(|s| s.to_str()).unwrap_or("").to_string()
                };
                let max_h = (self.page_h - self.margin_top - self.margin_bot) * 0.78;
                let draw_with_dims = |pw: &mut PdfWriter, w_px: usize, h_px: usize, draw_fn: &dyn Fn(&PdfWriter, f64, f64, f64, f64)| {
                    let aspect = (h_px as f64) / (w_px.max(1) as f64);
                    let mut draw_w = (w_px as f64 * 0.75).min(max_draw_w);
                    let mut draw_h = draw_w * aspect;
                    if draw_h > max_h {
                        let s = max_h / draw_h;
                        draw_h *= s;
                        draw_w *= s;
                    }
                    let total_h = draw_h + if caption.is_empty() { 10.0 } else { 24.0 };
                    pw.ensure_space(total_h);
                    let x = pw.margin_x + (content_w - draw_w) * 0.5;
                    draw_fn(pw, x, pw.y + 3.0, draw_w, draw_h);
                    pw.stroke_rect(x, pw.y + 3.0, draw_w, draw_h, pw.palette.border, 0.5, false);
                    pw.y += draw_h + 6.0;
                    if !caption.is_empty() {
                        let tw = pw.measure_text(&caption, 8.5, false, true, false);
                        pw.draw_text_run(
                            pw.margin_x + (content_w - tw) * 0.5,
                            pw.y + 8.0,
                            &caption,
                            8.5,
                            pw.palette.text_muted,
                            false,
                            true,
                            false,
                        );
                        pw.y += 14.0;
                    }
                };
                if let Some((cg_img, w_px, h_px)) = try_load_jpeg_passthrough(&resolved) {
                    draw_with_dims(self, w_px, h_px, &|pw, x, y_top, dw, dh| {
                        pw.draw_cg_image(x, y_top, dw, dh, cg_img);
                    });
                    unsafe {
                        CGImageRelease(cg_img);
                    }
                } else {
                    match decode_image_rgba(&resolved, 2400) {
                        Ok((w_px, h_px, rgba)) => {
                            draw_with_dims(self, w_px as usize, h_px as usize, &|pw, x, y_top, dw, dh| {
                                pw.draw_rgba_image(x, y_top, dw, dh, w_px, h_px, &rgba);
                            });
                        }
                        Err(e) => {
                            let msg = if e.contains("Operation not permitted")
                                || e.contains("Permission denied")
                            {
                                format!("[无权读取图片: {target}]")
                            } else {
                                format!("[图片加载失败: {target} ({e})]")
                            };
                            let items = self.tokenize_inline_items(&msg, self.base_fs * 0.9, false, self.palette.danger);
                            let lines = self.wrap_inline_items(items, content_w, self.base_fs * 0.9);
                            self.draw_wrapped_lines(&lines, self.margin_x, content_w, TableAlign::Left, 3.0, true);
                        }
                    }
                }
            } else if is_pdf_path(&resolved) {
                let page_0 = page_opt.unwrap_or(1).saturating_sub(1);
                if let Ok(sizes) = crate::pdf_viewer::inspect_pdf_pages(&resolved) {
                    if !sizes.is_empty() {
                        let idx = page_0.min(sizes.len() - 1);
                        let pt = sizes[idx];
                        let aspect = (pt.y as f64) / (pt.x.max(1.0) as f64);
                        let mut draw_w = max_draw_w.min(content_w * 0.92);
                        let mut draw_h = draw_w * aspect;
                        let max_h = (self.page_h - self.margin_top - self.margin_bot) * 0.80;
                        if draw_h > max_h {
                            let s = max_h / draw_h;
                            draw_h *= s;
                            draw_w *= s;
                        }
                        self.ensure_space(draw_h + 26.0);
                        let x = self.margin_x + (content_w - draw_w) * 0.5;
                        let y_top = self.y + 4.0;
                        let _ = crate::pdf_viewer::draw_pdf_page_into_cg(
                            &resolved,
                            idx,
                            self.ctx,
                            x,
                            self.cg_y(y_top + draw_h),
                            draw_w,
                            draw_h,
                        );
                        self.stroke_rect(x, y_top, draw_w, draw_h, self.palette.border_strong, 0.7, false);
                        self.y = y_top + draw_h + 5.0;
                        let name = resolved.file_name().and_then(|s| s.to_str()).unwrap_or("PDF");
                        let cap = format!("{name} · 第 {} / {} 页", idx + 1, sizes.len());
                        let tw = self.measure_text(&cap, 8.5, false, true, false);
                        self.draw_text_run(
                            self.margin_x + (content_w - tw) * 0.5,
                            self.y + 8.0,
                            &cap,
                            8.5,
                            self.palette.text_muted,
                            false,
                            true,
                            false,
                        );
                        self.y += 15.0;
                    }
                }
            } else if is_markdown_path(&resolved) {
                let (_, frag) = parse_page_fragment(target);
                let anchor = target.split_once('#').map(|(_, f)| f).filter(|_| frag.is_none());
                if let Some((title, lines)) = load_note_transclusion(&resolved, anchor) {
                    let body: Vec<CalloutBodyItem> = lines
                        .into_iter()
                        .map(CalloutBodyItem::Paragraph)
                        .collect();
                    self.emit_callout("quote", &title, &body, content_w);
                }
            }
        }
    }

    struct OwnedCgImage(CGImageRef);

    impl Drop for OwnedCgImage {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    CGImageRelease(self.0);
                }
            }
        }
    }

    enum PdfImageData {
        Jpeg(OwnedCgImage),
        Rgba { w: u32, h: u32, pixels: Vec<u8> },
    }

    enum InlineItem {
        Text {
            text: String,
            w: f64,
            size: f64,
            bold: bool,
            italic: bool,
            mono: bool,
            strike: bool,
            highlight: bool,
            color: Color32,
            link: Option<String>,
        },
        Math(MathVector),
        Image {
            data: PdfImageData,
            w_pt: f64,
            h_pt: f64,
            caption: Option<String>,
            display_break: bool,
        },
    }

    impl InlineItem {
        fn width(&self) -> f64 {
            match self {
                InlineItem::Text { w, .. } => *w,
                InlineItem::Math(m) => m.w_pt,
                InlineItem::Image { w_pt, .. } => *w_pt,
            }
        }
    }

    struct WrappedLine {
        items: Vec<InlineItem>,
        width: f64,
        ascent: f64,
        descent: f64,
    }

    fn build_wrapped_line(items: Vec<InlineItem>, width: f64, base_size: f64) -> WrappedLine {
        let mut ascent = base_size * 0.92;
        let mut descent = base_size * 0.30;
        for it in &items {
            match it {
                InlineItem::Text { size, .. } => {
                    ascent = ascent.max(*size * 0.94);
                    descent = descent.max(*size * 0.30);
                }
                InlineItem::Math(m) => {
                    let above = (m.h_pt - m.depth_pt).max(0.0);
                    ascent = ascent.max(above + 1.0);
                    descent = descent.max(m.depth_pt + 1.0);
                }
                InlineItem::Image {
                    h_pt,
                    caption,
                    display_break,
                    ..
                } => {
                    if *display_break {
                        ascent = ascent.max(*h_pt + 3.0);
                        descent = descent.max(if caption.is_some() { 16.0 } else { 4.0 });
                    } else {
                        ascent = ascent.max(*h_pt * 0.85 + 1.0);
                        descent = descent.max(*h_pt * 0.15 + 1.0);
                    }
                }
            }
        }
        WrappedLine {
            items,
            width,
            ascent,
            descent,
        }
    }

    enum CalloutRenderItem {
        Spacer,
        Lines(Vec<WrappedLine>),
        List {
            ordered: bool,
            marker: String,
            lines: Vec<WrappedLine>,
            task: Option<bool>,
        },
        Math(MathVector),
        Code {
            lang: String,
            code: String,
        },
    }

    pub fn export_impl(
        doc: &Document,
        source_path: Option<&Path>,
        vault_root: Option<&Path>,
        macros: &MacroRegistry,
        output_path: &Path,
        options: &PdfExportOptions,
    ) -> Result<PdfExportResult, String> {
        if let Some(parent) = output_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let (page_w, page_h) = options.paper_size.dimensions_pt();
        let raw_bytes = output_path.as_os_str().as_bytes();
        let media_box = CGRect {
            origin: CGPoint { x: 0.0, y: 0.0 },
            size: CGSize {
                width: page_w,
                height: page_h,
            },
        };

        unsafe {
            let url = CFURLCreateFromFileSystemRepresentation(
                std::ptr::null(),
                raw_bytes.as_ptr(),
                raw_bytes.len() as isize,
                0,
            );
            if url.is_null() {
                return Err("无法创建输出 PDF 文件路径".to_string());
            }
            let ctx = CGPDFContextCreateWithURL(url, &media_box, std::ptr::null());
            CFRelease(url);
            if ctx.is_null() {
                return Err("无法创建 CoreGraphics PDF 上下文".to_string());
            }
            let cs = CGColorSpaceCreateDeviceRGB();

            let mut writer = PdfWriter {
                ctx,
                cs,
                page_w,
                page_h,
                margin_x: 52.0,
                margin_top: 56.0,
                margin_bot: 54.0,
                y: 56.0,
                page_num: 0,
                page_open: false,
                palette: ThemePalette::nordic_paper(),
                font_style: options.font_style,
                base_fs: options.base_font_size.clamp(8.5, 16.0),
                include_hf: options.include_header_footer,
                doc_title: options.doc_title.clone(),
                macros,
                source_path,
                vault_root,
                math_fonts: MathFontCache::new(),
            };

            writer.emit_doc(doc);
            let pages = writer.page_num;

            CGPDFContextClose(ctx);
            drop(writer);
            CGColorSpaceRelease(cs);
            CGContextRelease(ctx);

            Ok(PdfExportResult {
                pages,
                output_path: output_path.to_path_buf(),
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exports_rich_math_markdown_to_valid_pdf() {
        let out_dir = std::path::PathBuf::from("/tmp/agy-scratch/obsidian-rs-pdf-test");
        let _ = std::fs::create_dir_all(&out_dir);

        // Create a tiny PNG figure to test embedded image
        let img_path = out_dir.join("fig_test.png");
        {
            let file = std::fs::File::create(&img_path).unwrap();
            let mut enc = png::Encoder::new(file, 160, 80);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            let mut w = enc.write_header().unwrap();
            let mut data = Vec::with_capacity(160 * 80 * 4);
            for y in 0..80 {
                for x in 0..160 {
                    let r = ((x as u32 * 255) / 160) as u8;
                    let g = ((y as u32 * 255) / 80) as u8;
                    data.extend_from_slice(&[r, g, 200, 255]);
                }
            }
            w.write_image_data(&data).unwrap();
        }

        let md = r#"# 数学分析核心定理讲义

本讲义测试 **加粗**、*斜体*、`inline_code`、~~删除线~~、行内公式 $e^{i\pi} + 1 = 0$ 与 [外部链接](https://example.com) 及 [[#定理示例|跳转定理]]。

> [!definition] 紧致空间
> 设 $(X, \tau)$ 是拓扑空间，若其任意开覆盖均存在有限子覆盖，则称 $X$ 为**紧致空间**。

> [!theorem] 巴拿赫不动点定理
> 设 $(X, d)$ 为非空完备度量空间，$T: X \to X$ 满足压缩条件：
> $$
> d(Tx, Ty) \le k \cdot d(x, y), \quad 0 \le k < 1
> $$
> 则 $T$ 存在唯一不动点 $x^* \in X$。

> [!proof]
> 构造 Picard 迭代序列 $x_{n+1} = T(x_n)$，利用几何级数 $\sum_{n=0}^{\infty} k^n = \frac{1}{1-k}$ 可证其为 Cauchy 列。

## 符号对照表

| 符号 | 含义 | 性质 |
| :--- | :---: | ---: |
| $\norm{x}_2$ | 欧氏范数 | 正定、齐次 |
| $\inner{u}{v}$ | 内积 | 双线性对称 |

## 算法流程（Mermaid）

```mermaid
flowchart LR
    A[初始点 x0] --> B[迭代 x_n+1 = T(x_n)]
    B --> C{误差 < eps?}
    C -->|否| B
    C -->|是| D([返回不动点 x*])
```

## 数值验证代码

```python
def fixed_point(T, x0: float, tol: float = 1e-8) -> float:
    # Picard iteration
    x = x0
    while abs(T(x) - x) > tol:
        x = T(x)
    return x
```

```rust
pub fn norm2(v: &[f64]) -> f64 {
    v.iter().map(|x| x * x).sum::<f64>().sqrt()
}
```

## 教材截图嵌入

![测试渐变图|240](fig_test.png)
"#;

        let doc = Document::new(md);
        let mut macros = MacroRegistry::new();
        macros.load_tex_str(crate::macros::DEFAULT_MACROS_TEX);
        let out_pdf = out_dir.join("export_test.pdf");
        let res = export_markdown_to_pdf(
            &doc,
            Some(&out_dir.join("test.md")),
            Some(&out_dir),
            &macros,
            &out_pdf,
            &PdfExportOptions {
                doc_title: "数学分析核心定理讲义".to_string(),
                ..Default::default()
            },
        )
        .expect("pdf export should succeed");
        assert!(res.pages >= 1);
        let bytes = std::fs::read(&out_pdf).unwrap();
        assert!(bytes.starts_with(b"%PDF-"));
        assert!(bytes.len() > 2048);

        // Render page 1 to PNG so we can visually inspect quality!
        let (w, h, rgba, total, _) =
            crate::pdf_viewer::render_pdf_page_rgba(&out_pdf, 0, 1200, false).unwrap();
        assert_eq!(total, res.pages);
        let p1 = out_dir.join("page1.png");
        let f = std::fs::File::create(&p1).unwrap();
        let mut enc = png::Encoder::new(f, w, h);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().unwrap().write_image_data(&rgba).unwrap();
        if total > 1 {
            let (w2, h2, rgba2, _, _) =
                crate::pdf_viewer::render_pdf_page_rgba(&out_pdf, 1, 1200, false).unwrap();
            let p2 = out_dir.join("page2.png");
            let f2 = std::fs::File::create(&p2).unwrap();
            let mut enc2 = png::Encoder::new(f2, w2, h2);
            enc2.set_color(png::ColorType::Rgba);
            enc2.set_depth(png::BitDepth::Eight);
            enc2.write_header().unwrap().write_image_data(&rgba2).unwrap();
        }
    }

    #[test]
    fn exports_vector_math_edge_cases_and_jpeg_passthrough() {
        let out_dir = std::path::PathBuf::from("/tmp/agy-scratch/obsidian-rs-pdf-edge-test");
        let _ = std::fs::create_dir_all(&out_dir);

        // Convert a tiny PNG to JPEG via sips (macOS built-in) to test DCTDecode pass-through.
        let src_png = out_dir.join("src.png");
        let jpg_path = out_dir.join("sample.jpg");
        {
            let file = std::fs::File::create(&src_png).unwrap();
            let mut enc = png::Encoder::new(file, 160, 100);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            let mut w = enc.write_header().unwrap();
            let mut data = Vec::with_capacity(160 * 100 * 4);
            for y in 0..100 {
                for x in 0..160 {
                    data.extend_from_slice(&[
                        ((x * 255) / 160) as u8,
                        120,
                        ((y * 255) / 100) as u8,
                        255,
                    ]);
                }
            }
            w.write_image_data(&data).unwrap();
        }
        let sips_ok = std::process::Command::new("sips")
            .args(["-s", "format", "jpeg"])
            .arg(&src_png)
            .args(["--out"])
            .arg(&jpg_path)
            .status()
            .map(|s| s.success())
            .unwrap_or(false);

        let md = format!(
            r#"# 矢量数学边界测试

$$
\sqrt{{\frac{{x^2 + 1}}{{y}}}} \quad \xrightarrow{{\text{{收敛}}}} \quad \mathbb{{R}}^n, \mathbf{{A}}, \mathcal{{L}}, \mathfrak{{g}}
$$

$$
\begin{{pmatrix}} a & b \\ c & d \end{{pmatrix}} \quad \left\{{ \begin{{aligned}} f(x) &= \int_0^{{\infty}} e^{{-t^2}} \dd t \\ g(x) &= \begin{{cases}} 1 & x \ge 0 \\ 0 & x < 0 \end{{cases}} \end{{aligned}} \right.
$$

$$
\left(\frac{{\frac{{1}}{{x}} + \frac{{1}}{{y}}}}{{z}}\right) + \textcolor{{blue}}{{\mathrm{{Tr}}(M)}} + \cancel{{x^2}}
$$

{}
"#,
            if sips_ok {
                "![JPEG 直传测试|220](sample.jpg)"
            } else {
                ""
            }
        );

        let doc = Document::new(&md);
        let mut macros = MacroRegistry::new();
        macros.load_tex_str(crate::macros::DEFAULT_MACROS_TEX);
        let out_pdf = out_dir.join("edge_test.pdf");
        let res = export_markdown_to_pdf(
            &doc,
            Some(&out_dir.join("edge.md")),
            Some(&out_dir),
            &macros,
            &out_pdf,
            &PdfExportOptions {
                doc_title: "矢量数学边界测试".to_string(),
                ..Default::default()
            },
        )
        .expect("edge pdf export should succeed");
        assert!(res.pages >= 1);

        let pdf_bytes = std::fs::read(&out_pdf).unwrap();
        assert!(pdf_bytes.starts_with(b"%PDF-"));
        if sips_ok {
            // Confirm JPEG compressed stream passed through directly via DCTDecode (not re-encoded as raw RGBA).
            let has_dct = pdf_bytes.windows(10).any(|w| w == b"/DCTDecode");
            assert!(has_dct, "expected embedded JPEG to remain DCTDecode-compressed");
        }
        // Only the optional JPEG image XObject should exist; zero math raster images.
        let image_count = pdf_bytes
            .windows(b"/Subtype /Image".len())
            .filter(|w| *w == b"/Subtype /Image")
            .count();
        assert!(
            image_count <= usize::from(sips_ok),
            "expected no math raster images, found {image_count} /Subtype /Image occurrences"
        );

        let (w, h, rgba, _, _) =
            crate::pdf_viewer::render_pdf_page_rgba(&out_pdf, 0, 1200, false).unwrap();
        let f = std::fs::File::create(out_dir.join("edge_page1.png")).unwrap();
        let mut enc = png::Encoder::new(f, w, h);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().unwrap().write_image_data(&rgba).unwrap();
    }

    #[test]
    fn embeds_inline_images_in_paragraphs_callouts_and_tables() {
        let out_dir = std::path::PathBuf::from("/tmp/agy-scratch/obsidian-rs-inline-img-pdf");
        let assets = out_dir.join("assets");
        let _ = std::fs::remove_dir_all(&out_dir);
        std::fs::create_dir_all(&assets).unwrap();

        let img_path = assets.join("Pasted image 20261230-124812.png");
        let (w, h) = (160u32, 90u32);
        let mut pixels = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                pixels.extend_from_slice(&[
                    ((x * 255) / w) as u8,
                    ((y * 255) / h) as u8,
                    160u8,
                    255u8,
                ]);
            }
        }
        {
            let f = std::fs::File::create(&img_path).unwrap();
            let mut enc = png::Encoder::new(f, w, h);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            enc.write_header().unwrap().write_image_data(&pixels).unwrap();
        }

        let md = "\
# 内联图片导出测试

and through the graph ![[assets/Pasted image 20261230-124812.png]]

percent encoded inline ![示意图|180](assets/Pasted%20image%2020261230-124812.png) tail text

> [!note] Callout with image
> 看下图 ![[assets/Pasted image 20261230-124812.png|200]]

| 项目 | 图片 |
| --- | --- |
| 示例 | ![[assets/Pasted image 20261230-124812.png|120]] |
";
        let doc = Document::new(md);
        let mut macros = MacroRegistry::new();
        macros.load_tex_str(crate::macros::DEFAULT_MACROS_TEX);
        let out_pdf = out_dir.join("inline_img_test.pdf");
        let res = export_markdown_to_pdf(
            &doc,
            Some(&out_dir.join("test.md")),
            Some(&out_dir),
            &macros,
            &out_pdf,
            &PdfExportOptions {
                doc_title: "内联图片测试".to_string(),
                ..Default::default()
            },
        )
        .expect("inline image pdf export should succeed");
        assert!(res.pages >= 1);

        let pdf_bytes = std::fs::read(&out_pdf).unwrap();
        assert!(pdf_bytes.starts_with(b"%PDF-"));
        let image_count = pdf_bytes
            .windows(b"/Subtype /Image".len())
            .filter(|w| *w == b"/Subtype /Image")
            .count();
        assert!(
            image_count >= 1,
            "expected embedded /Subtype /Image XObject, found 0"
        );
        // Ensure the table cell image was NOT broken by the `|` inside `![[...|120]]`.
        assert!(
            doc.blocks.iter().any(|b| matches!(
                &b.kind,
                crate::document::BlockKind::Table { rows, .. }
                    if rows.first().and_then(|r| r.get(1)).is_some_and(|c| c.contains("]]"))
            )),
            "expected table cell to preserve wikilink width syntax `![[...|120]]`"
        );

        let (rw, rh, rgba, _, _) =
            crate::pdf_viewer::render_pdf_page_rgba(&out_pdf, 0, 1200, false).unwrap();
        let f = std::fs::File::create(out_dir.join("inline_img_page1.png")).unwrap();
        let mut enc = png::Encoder::new(f, rw, rh);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().unwrap().write_image_data(&rgba).unwrap();
    }
}
