use std::collections::HashSet;
use std::ffi::{c_void, CStr, CString};
use std::sync::OnceLock;

use image::RgbaImage;
use objc2::encode::{Encode, Encoding, RefEncode};
use objc2::rc::autoreleasepool;
use objc2::runtime::{AnyClass, AnyObject};
use objc2::{msg_send, sel};

use crate::settings::Language;

use super::icon_filter::filter_icon_hallucinations;
use super::preprocess::{
    invert_rgba, merge_with_consensus, prepare_grayscale_detail, sampled_mean_luma,
};
use super::{prioritized_ocr_languages, NormalizedLine, NormalizedWord, TextOrientation};

#[repr(C)]
struct CGImage {
    _priv: [u8; 0],
}

// SAFETY: Opaque CoreGraphics `CGImageRef` pointer encoding (`^{CGImage=}`).
unsafe impl RefEncode for CGImage {
    const ENCODING_REF: Encoding = Encoding::Pointer(&Encoding::Struct("CGImage", &[]));
}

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

#[repr(C)]
#[derive(Clone, Copy)]
struct NSRange {
    location: usize,
    length: usize,
}

// SAFETY: Layout matches Apple's `CGPoint` (`{CGPoint=dd}`).
unsafe impl Encode for CGPoint {
    const ENCODING: Encoding = Encoding::Struct("CGPoint", &[f64::ENCODING, f64::ENCODING]);
}

// SAFETY: Layout matches Apple's `CGSize` (`{CGSize=dd}`).
unsafe impl Encode for CGSize {
    const ENCODING: Encoding = Encoding::Struct("CGSize", &[f64::ENCODING, f64::ENCODING]);
}

// SAFETY: Layout matches Apple's `CGRect` (`{CGRect={CGPoint=dd}{CGSize=dd}}`).
unsafe impl Encode for CGRect {
    const ENCODING: Encoding = Encoding::Struct("CGRect", &[CGPoint::ENCODING, CGSize::ENCODING]);
}

// SAFETY: Layout matches Apple's `NSRange` (`{_NSRange=QQ}` on 64-bit).
unsafe impl Encode for NSRange {
    const ENCODING: Encoding =
        Encoding::Struct("_NSRange", &[usize::ENCODING, usize::ENCODING]);
}

#[link(name = "Vision", kind = "framework")]
unsafe extern "C" {}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGColorSpaceCreateDeviceRGB() -> *mut c_void;
    fn CGColorSpaceCreateDeviceGray() -> *mut c_void;
    fn CGColorSpaceRelease(space: *mut c_void);
    fn CGDataProviderCreateWithData(
        info: *mut c_void,
        data: *const u8,
        size: usize,
        release_data: *const c_void,
    ) -> *mut c_void;
    fn CGDataProviderRelease(provider: *mut c_void);
    fn CGImageCreate(
        width: usize,
        height: usize,
        bits_per_component: usize,
        bits_per_pixel: usize,
        bytes_per_row: usize,
        space: *mut c_void,
        bitmap_info: u32,
        provider: *mut c_void,
        decode: *const f64,
        should_interpolate: bool,
        intent: u32,
    ) -> *mut CGImage;
    fn CGImageRelease(image: *mut CGImage);
}

fn vision_rect_to_norm(r: CGRect) -> [f32; 4] {
    let x0 = r.origin.x as f32;
    let x1 = (r.origin.x + r.size.width) as f32;
    // Vision uses bottom-left normalized coordinates; convert to top-left [0, 1].
    let y0 = (1.0 - (r.origin.y + r.size.height)) as f32;
    let y1 = (1.0 - r.origin.y) as f32;
    [
        x0.clamp(0.0, 1.0),
        y0.clamp(0.0, 1.0),
        x1.clamp(0.0, 1.0),
        y1.clamp(0.0, 1.0),
    ]
}

unsafe fn vision_observation_orientation(obs: *mut AnyObject) -> TextOrientation {
    let tl_sel = sel!(topLeft);
    let tr_sel = sel!(topRight);
    // SAFETY: `obs` is a `VNRecognizedTextObservation` (subclass of `VNRectangleObservation` / `VNDetectedObjectObservation`).
    unsafe {
        let has_tl: bool = msg_send![obs, respondsToSelector: tl_sel];
        let has_tr: bool = msg_send![obs, respondsToSelector: tr_sel];
        if !has_tl || !has_tr {
            return TextOrientation::Deg0;
        }
        let tl: CGPoint = msg_send![obs, topLeft];
        let tr: CGPoint = msg_send![obs, topRight];
        let dx = tr.x - tl.x;
        let dy = tr.y - tl.y;
        if dx.abs() >= dy.abs() {
            if dx >= 0.0 {
                TextOrientation::Deg0
            } else {
                TextOrientation::Deg180
            }
        } else if dy <= 0.0 {
            TextOrientation::Deg90
        } else {
            TextOrientation::Deg270
        }
    }
}

unsafe fn nsstring_to_rust(ns_str: *mut AnyObject) -> String {
    if ns_str.is_null() {
        return String::new();
    }
    // SAFETY: `ns_str` is a valid `NSString`; `UTF8String` returns a null-terminated C string.
    let ptr: *const std::ffi::c_char = unsafe { msg_send![ns_str, UTF8String] };
    if ptr.is_null() {
        return String::new();
    }
    // SAFETY: `ptr` is valid for the current autoreleasepool scope.
    unsafe { CStr::from_ptr(ptr) }.to_string_lossy().into_owned()
}

unsafe fn build_ns_lang_array(codes: &[&str]) -> Option<*mut AnyObject> {
    let arr_cls = AnyClass::get(c"NSMutableArray")?;
    let str_cls = AnyClass::get(c"NSString")?;
    // SAFETY: Standard Foundation `NSMutableArray` and `NSString` autoreleased creation.
    unsafe {
        let arr: *mut AnyObject = msg_send![arr_cls, arrayWithCapacity: codes.len()];
        if arr.is_null() {
            return None;
        }
        for &code in codes {
            let Ok(cstr) = CString::new(code) else {
                continue;
            };
            let ns: *mut AnyObject = msg_send![str_cls, stringWithUTF8String: cstr.as_ptr()];
            if !ns.is_null() {
                let _: () = msg_send![arr, addObject: ns];
            }
        }
        Some(arr)
    }
}

fn vision_current_revision() -> usize {
    static REV: OnceLock<usize> = OnceLock::new();
    *REV.get_or_init(|| {
        let Some(req_cls) = AnyClass::get(c"VNRecognizeTextRequest") else {
            return 2;
        };
        let sel = sel!(currentRevision);
        // SAFETY: `VNRecognizeTextRequest` class method `+currentRevision` returns `NSUInteger`.
        unsafe {
            let ok: bool = msg_send![req_cls, respondsToSelector: sel];
            if ok {
                msg_send![req_cls, currentRevision]
            } else {
                2
            }
        }
    })
}

fn supported_vision_languages() -> &'static HashSet<String> {
    static LANGS: OnceLock<HashSet<String>> = OnceLock::new();
    LANGS.get_or_init(|| {
        let mut set = HashSet::new();
        let Some(req_cls) = AnyClass::get(c"VNRecognizeTextRequest") else {
            return set;
        };
        autoreleasepool(|_| unsafe {
            let req: *mut AnyObject = msg_send![req_cls, alloc];
            let req: *mut AnyObject = msg_send![req, init];
            if req.is_null() {
                return;
            }
            let _: () = msg_send![req, setRecognitionLevel: 0isize];
            let sel = sel!(supportedRecognitionLanguagesAndReturnError:);
            let supports: bool = msg_send![req, respondsToSelector: sel];
            if supports {
                let mut err: *mut AnyObject = std::ptr::null_mut();
                let arr: *mut AnyObject =
                    msg_send![req, supportedRecognitionLanguagesAndReturnError: &mut err];
                if !arr.is_null() {
                    let count: usize = msg_send![arr, count];
                    for i in 0..count {
                        let s: *mut AnyObject = msg_send![arr, objectAtIndex: i];
                        let code = nsstring_to_rust(s);
                        if !code.is_empty() {
                            set.insert(code);
                        }
                    }
                }
            }
            let _: () = msg_send![req, release];
        });
        set
    })
}

#[allow(clippy::too_many_arguments)]
fn run_vision_pass_bytes(
    raw: &[u8],
    w: usize,
    h: usize,
    grayscale: bool,
    langs: &[&str],
    min_text_height: f32,
    language_correction: bool,
    auto_detect_lang: bool,
    pass_bit: u8,
) -> Result<Vec<NormalizedLine>, String> {
    let bpp = if grayscale { 8 } else { 32 };
    let row_bytes = if grayscale { w } else { w * 4 };
    if w == 0 || h == 0 || raw.len() < row_bytes * h {
        return Ok(Vec::new());
    }

    autoreleasepool(|_| {
        // RGBA8: kCGBitmapByteOrderDefault (0) | kCGImageAlphaNoneSkipLast (5) = 5
        // Gray8: kCGImageAlphaNone (0)
        let bitmap_info: u32 = if grayscale { 0 } else { 5 };
        const RENDERING_INTENT_DEFAULT: u32 = 0;

        // SAFETY: CoreGraphics C FFI calls with valid pixel buffer alive for the duration of `performRequests`.
        let cg_image = unsafe {
            let space = if grayscale {
                CGColorSpaceCreateDeviceGray()
            } else {
                CGColorSpaceCreateDeviceRGB()
            };
            if space.is_null() {
                return Err("CGColorSpaceCreate failed".to_string());
            }
            let provider = CGDataProviderCreateWithData(
                std::ptr::null_mut(),
                raw.as_ptr(),
                raw.len(),
                std::ptr::null(),
            );
            if provider.is_null() {
                CGColorSpaceRelease(space);
                return Err("CGDataProviderCreateWithData failed".to_string());
            }
            let cg = CGImageCreate(
                w,
                h,
                8,
                bpp,
                row_bytes,
                space,
                bitmap_info,
                provider,
                std::ptr::null(),
                false,
                RENDERING_INTENT_DEFAULT,
            );
            CGDataProviderRelease(provider);
            CGColorSpaceRelease(space);
            if cg.is_null() {
                return Err("CGImageCreate failed".to_string());
            }
            cg
        };

        let Some(handler_cls) = AnyClass::get(c"VNImageRequestHandler") else {
            // SAFETY: `cg_image` is non-null.
            unsafe { CGImageRelease(cg_image) };
            return Err("Vision framework unavailable".to_string());
        };
        let Some(req_cls) = AnyClass::get(c"VNRecognizeTextRequest") else {
            // SAFETY: `cg_image` is non-null.
            unsafe { CGImageRelease(cg_image) };
            return Err("VNRecognizeTextRequest unavailable".to_string());
        };
        let Some(dict_cls) = AnyClass::get(c"NSDictionary") else {
            // SAFETY: `cg_image` is non-null.
            unsafe { CGImageRelease(cg_image) };
            return Err("NSDictionary unavailable".to_string());
        };
        let Some(arr_cls) = AnyClass::get(c"NSArray") else {
            // SAFETY: `cg_image` is non-null.
            unsafe { CGImageRelease(cg_image) };
            return Err("NSArray unavailable".to_string());
        };

        // SAFETY: All Objective-C classes and selectors are standard macOS Vision/Foundation APIs.
        unsafe {
            let empty_dict: *mut AnyObject = msg_send![dict_cls, dictionary];
            let handler: *mut AnyObject = msg_send![handler_cls, alloc];
            let handler: *mut AnyObject =
                msg_send![handler, initWithCGImage: cg_image, options: empty_dict];
            if handler.is_null() {
                CGImageRelease(cg_image);
                return Err("Failed to create VNImageRequestHandler".to_string());
            }

            let req: *mut AnyObject = msg_send![req_cls, alloc];
            let req: *mut AnyObject = msg_send![req, init];
            if req.is_null() {
                let _: () = msg_send![handler, release];
                CGImageRelease(cg_image);
                return Err("Failed to create VNRecognizeTextRequest".to_string());
            }

            // 0 = VNRequestTextRecognitionLevelAccurate
            let _: () = msg_send![req, setRecognitionLevel: 0isize];
            let _: () = msg_send![req, setMinimumTextHeight: min_text_height];
            let _: () = msg_send![req, setUsesLanguageCorrection: language_correction];

            let rec_langs_sel = sel!(setRecognitionLanguages:);
            let supports_rec_langs: bool = msg_send![req, respondsToSelector: rec_langs_sel];
            if supports_rec_langs && let Some(ns_langs) = build_ns_lang_array(langs) {
                let _: () = msg_send![req, setRecognitionLanguages: ns_langs];
            }

            let auto_lang_sel = sel!(setAutomaticallyDetectsLanguage:);
            let supports_auto_lang: bool = msg_send![req, respondsToSelector: auto_lang_sel];
            if supports_auto_lang {
                let _: () = msg_send![req, setAutomaticallyDetectsLanguage: auto_detect_lang];
            }

            let req_arr: *mut AnyObject = msg_send![arr_cls, arrayWithObject: req];
            let mut err: *mut AnyObject = std::ptr::null_mut();
            let ok: bool = msg_send![handler, performRequests: req_arr, error: &mut err];
            if !ok {
                let msg = if !err.is_null() {
                    let desc: *mut AnyObject = msg_send![err, localizedDescription];
                    nsstring_to_rust(desc)
                } else {
                    "Vision OCR request failed".to_string()
                };
                let _: () = msg_send![req, release];
                let _: () = msg_send![handler, release];
                CGImageRelease(cg_image);
                return Err(msg);
            }

            let results: *mut AnyObject = msg_send![req, results];
            let count: usize = if results.is_null() {
                0
            } else {
                msg_send![results, count]
            };

            let mut out = Vec::with_capacity(count);
            for i in 0..count {
                let obs: *mut AnyObject = msg_send![results, objectAtIndex: i];
                if obs.is_null() {
                    continue;
                }
                let line_bbox: CGRect = msg_send![obs, boundingBox];
                let orientation = vision_observation_orientation(obs);
                let top_cands: *mut AnyObject = msg_send![obs, topCandidates: 2usize];
                if top_cands.is_null() {
                    continue;
                }
                let cand_count: usize = msg_send![top_cands, count];
                if cand_count == 0 {
                    continue;
                }
                let cand: *mut AnyObject = msg_send![top_cands, objectAtIndex: 0usize];
                if cand.is_null() {
                    continue;
                }
                let ns_str: *mut AnyObject = msg_send![cand, string];
                let confidence: f32 = msg_send![cand, confidence];
                let cand_margin = if cand_count >= 2 {
                    let cand2: *mut AnyObject = msg_send![top_cands, objectAtIndex: 1usize];
                    if !cand2.is_null() {
                        let c2: f32 = msg_send![cand2, confidence];
                        (confidence - c2).clamp(0.0, 1.0)
                    } else {
                        confidence.clamp(0.0, 1.0)
                    }
                } else {
                    confidence.clamp(0.0, 1.0)
                };
                let text = nsstring_to_rust(ns_str);
                if text.trim().is_empty() {
                    continue;
                }

                let mut words = Vec::new();
                let mut utf16_offset = 0usize;
                let mut byte_idx = 0usize;
                while byte_idx < text.len() {
                    let rest = &text[byte_idx..];
                    let ws_bytes = rest
                        .char_indices()
                        .find(|&(_, ch)| !ch.is_whitespace())
                        .map_or(rest.len(), |(idx, _)| idx);
                    if ws_bytes > 0 {
                        utf16_offset += rest[..ws_bytes].encode_utf16().count();
                        byte_idx += ws_bytes;
                        continue;
                    }
                    let word_end = rest
                        .char_indices()
                        .find(|&(_, ch)| ch.is_whitespace())
                        .map_or(rest.len(), |(idx, _)| idx);
                    let word_str = &rest[..word_end];
                    let word_utf16_len = word_str.encode_utf16().count();
                    let ns_range = NSRange {
                        location: utf16_offset,
                        length: word_utf16_len,
                    };
                    let mut box_err: *mut AnyObject = std::ptr::null_mut();
                    let rect_obs: *mut AnyObject =
                        msg_send![cand, boundingBoxForRange: ns_range, error: &mut box_err];
                    let word_norm = if !rect_obs.is_null() {
                        let wb: CGRect = msg_send![rect_obs, boundingBox];
                        vision_rect_to_norm(wb)
                    } else {
                        vision_rect_to_norm(line_bbox)
                    };
                    words.push(NormalizedWord {
                        text: word_str.to_string(),
                        norm_rect: word_norm,
                        confidence,
                        cand_margin,
                        pass_mask: pass_bit,
                        pass_exact_agree: false,
                    });
                    utf16_offset += word_utf16_len;
                    byte_idx += word_end;
                }

                out.push(NormalizedLine {
                    text,
                    norm_rect: vision_rect_to_norm(line_bbox),
                    words,
                    orientation,
                });
            }

            let _: () = msg_send![req, release];
            let _: () = msg_send![handler, release];
            CGImageRelease(cg_image);
            Ok(out)
        }
    })
}

fn is_useful_fallback_word(w: &NormalizedWord) -> bool {
    let text = w.text.trim();
    let mut chars = text.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if chars.next().is_some() {
        return true;
    }
    if w.confidence < 0.70 {
        return false;
    }
    first.is_alphanumeric()
        || matches!(
            first,
            '@' | '#' | '$' | '%' | '^' | '&' | '*' | '+' | '=' | '/' | '\\' | '~' | '?' | '!' | '€' | '£' | '¥' | '₴' | '¢'
        )
}

pub(super) fn recognize_normalized(
    img: &RgbaImage,
    lang: Language,
) -> Result<Vec<NormalizedLine>, String> {
    let supported = supported_vision_languages();
    let raw_langs = prioritized_ocr_languages(lang);
    let langs: Vec<&str> = if supported.is_empty() {
        raw_langs
    } else {
        let filtered: Vec<&str> = raw_langs
            .into_iter()
            .filter(|code| supported.contains(*code))
            .collect();
        if filtered.is_empty() {
            vec!["en-US"]
        } else {
            filtered
        }
    };

    let mean_luma = sampled_mean_luma(img);
    let rev = vision_current_revision();
    // Vision Rev 3 (macOS 13+) handles dark UI natively without global inversion (which hurts
    // mixed dark+light screenshots). Only invert globally on macOS 12 (Rev 2).
    let inverted_storage = if rev < 3 && mean_luma < 128 {
        Some(invert_rgba(img))
    } else {
        None
    };
    let primary_img = inverted_storage.as_ref().unwrap_or(img);

    // Parallel Pass 1 (10-lang accurate + language correction) + Pass 2 (border-dissolving 2x Catmull-Rom gray).
    let (primary_res, detail_res) = std::thread::scope(|s| {
        let h1 = s.spawn(|| {
            run_vision_pass_bytes(
                primary_img.as_raw(),
                primary_img.width() as usize,
                primary_img.height() as usize,
                false,
                &langs,
                0.007,
                true,
                false,
                0b1,
            )
        });
        let h2 = s.spawn(|| {
            let (gw, gh, gray_buf) = prepare_grayscale_detail(img, mean_luma);
            run_vision_pass_bytes(
                &gray_buf,
                gw as usize,
                gh as usize,
                true,
                &langs,
                0.0,
                false,
                false,
                0b10,
            )
        });
        (
            h1.join().unwrap_or_else(|_| Err("OCR pass 1 panicked".into())),
            h2.join().unwrap_or_else(|_| Err("OCR pass 2 panicked".into())),
        )
    });

    let mut lines = primary_res?;
    if let Ok(extra_lines) = detail_res {
        let (filtered_p1, rejected_p1) = filter_icon_hallucinations(img, lines, &[]);
        let p1_neighbors: Vec<[f32; 4]> = filtered_p1
            .iter()
            .flat_map(|l| l.words.iter())
            .filter(|w| w.text.chars().filter(|c| c.is_alphanumeric()).count() >= 2)
            .map(|w| w.norm_rect)
            .take(12)
            .collect();
        let (filtered_p2, _) = filter_icon_hallucinations(img, extra_lines, &p1_neighbors);
        lines = filtered_p1;
        merge_with_consensus(&mut lines, filtered_p2, &rejected_p1, is_useful_fallback_word);
    } else {
        let (filtered_p1, _) = filter_icon_hallucinations(img, lines, &[]);
        lines = filtered_p1;
    }

    Ok(lines)
}
