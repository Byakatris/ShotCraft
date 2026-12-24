use ab_glyph::FontArc;
use egui::{Color32, Pos2, Rect, Vec2};
use image::{Rgba, RgbaImage};

use crate::settings::{AppSettings, TextFont};

use super::raster::{
    pixelate_region, render_export, smooth_blur_region, smooth_blur_rounded_region,
};
use super::*;

#[test]
fn embedded_fonts_parse_and_roundtrip() {
    assert!(FontArc::try_from_slice(ROBOTO_FONT_BYTES).is_ok());
    assert_eq!(AppSettings::default().text_font, TextFont::Roboto);
    assert!(font_for(TextFont::GostTypeAU).is_some());
    for tf in TextFont::ALL {
        assert_eq!(TextFont::from_code(tf.code()), tf);
    }
}

#[test]
fn tool_code_roundtrip() {
    let all = [
        Tool::Move,
        Tool::Pen,
        Tool::Marker,
        Tool::Line,
        Tool::Arrow,
        Tool::Text,
        Tool::Ellipse,
        Tool::Rect,
        Tool::Step,
        Tool::Blur,
    ];
    for t in all {
        assert_eq!(Tool::from_code(t.code()), t);
    }
}

#[test]
fn wrap_text_edge_cases_never_panic() {
    let (l0, s0) = wrap_text_lines("", 24.0, TextFont::Roboto, Some(40.0));
    assert!(!l0.is_empty() && s0.x >= 24.0 && s0.y > 0.0);

    let (l1, _) = wrap_text_lines(
        "СуперДовгеСловоБезПробілівЯкеМаєПеренестись",
        24.0,
        TextFont::Roboto,
        Some(60.0),
    );
    assert!(l1.len() >= 2);

    let (l2, _) = wrap_text_lines("Привіт світ тест", 24.0, TextFont::Roboto, Some(1.0));
    assert!(l2.len() >= 2);
}

#[test]
fn blur_and_pixelate_edge_cases_never_panic() {
    let mut img = RgbaImage::new(10, 10);
    smooth_blur_region(&mut img, 8, 8, 2, 2, 10);
    smooth_blur_region(&mut img, -50, -50, -10, -10, 10);
    smooth_blur_region(&mut img, 50, 50, 100, 100, 10);
    smooth_blur_region(&mut img, 0, 0, 10, 10, 0);

    pixelate_region(&mut img, 8, 8, 2, 2, 8);
    pixelate_region(&mut img, -20, -20, 50, 50, 8);

    let mut checkerboard = RgbaImage::new(8, 8);
    for y in 0..8u32 {
        for x in 0..8u32 {
            let c = if (x + y) % 2 == 0 { 0 } else { 200 };
            checkerboard.put_pixel(x, y, Rgba([c, c, c, 255]));
        }
    }
    pixelate_region(&mut checkerboard, 0, 0, 8, 8, 8);
    assert_eq!(*checkerboard.get_pixel(0, 0), Rgba([100, 100, 100, 255]));
    assert_eq!(*checkerboard.get_pixel(7, 7), Rgba([100, 100, 100, 255]));
}

#[test]
fn render_export_tiny_and_empty_images_never_panic() {
    let empty = RgbaImage::new(0, 0);
    let out_empty = render_export(
        &empty,
        Rect::from_min_max(Pos2::ZERO, Pos2::new(10.0, 10.0)),
        1.0,
        &[],
    );
    assert_eq!((out_empty.width(), out_empty.height()), (1, 1));

    let tiny = RgbaImage::from_pixel(1, 1, Rgba([10, 20, 30, 255]));
    let anns = vec![
        Annotation::Blur {
            rect: Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            radius: 5.0,
            pixelate: false,
        },
        Annotation::Rect {
            rect: Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            color: Color32::RED,
            thickness: 4.0,
            filled: true,
        },
    ];
    let out_tiny = render_export(
        &tiny,
        Rect::from_min_max(Pos2::ZERO, Pos2::new(50.0, 50.0)),
        2.0,
        &anns,
    );
    assert_eq!((out_tiny.width(), out_tiny.height()), (1, 1));
}

#[test]
fn render_export_all_annotations_and_vector_step() {
    let src = RgbaImage::from_pixel(120, 120, Rgba([30, 40, 60, 255]));
    let anns = vec![
        Annotation::Pen {
            points: vec![Pos2::new(10.0, 10.0)],
            color: Color32::WHITE,
            thickness: 5.0,
            dashed: false,
        },
        Annotation::Marker {
            points: vec![Pos2::new(15.0, 15.0), Pos2::new(110.0, 100.0)],
            color: Color32::YELLOW,
            thickness: 5.0,
            dashed: false,
        },
        Annotation::Line {
            start: Pos2::new(5.0, 5.0),
            end: Pos2::new(80.0, 80.0),
            color: Color32::GREEN,
            thickness: 4.0,
            dashed: false,
        },
        Annotation::Arrow {
            start: Pos2::new(20.0, 90.0),
            end: Pos2::new(90.0, 20.0),
            color: Color32::RED,
            thickness: 5.0,
            dashed: false,
        },
        Annotation::Rect {
            rect: Rect::from_min_max(Pos2::new(10.0, 10.0), Pos2::new(50.0, 50.0)),
            color: Color32::BLUE,
            thickness: 4.0,
            filled: true,
        },
        Annotation::Ellipse {
            rect: Rect::from_min_max(Pos2::new(40.0, 40.0), Pos2::new(90.0, 80.0)),
            color: Color32::LIGHT_BLUE,
            thickness: 3.0,
            filled: false,
        },
        Annotation::Blur {
            rect: Rect::from_min_max(Pos2::new(20.0, 20.0), Pos2::new(70.0, 70.0)),
            radius: 8.0,
            pixelate: true,
        },
        Annotation::Text {
            pos: Pos2::new(60.0, 60.0),
            text: "Тест кирилиці".to_string(),
            color: Color32::WHITE,
            size: 24.0,
            arrow_to: Some(Pos2::new(20.0, 20.0)),
            thickness: 5.0,
            placement: TextPlacement::CenterTop,
            font: TextFont::Roboto,
            box_size: Some(Vec2::new(80.0, 90.0)),
        },
        Annotation::Step {
            pos: Pos2::new(100.0, 100.0),
            number: 42,
            color: Color32::from_rgb(10, 20, 30),
            radius: 14.0,
        },
    ];
    let out = render_export(
        &src,
        Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(120.0, 120.0)),
        1.0,
        &anns,
    );
    assert_eq!(out.width(), 120);
    assert_eq!(out.height(), 120);

    let mut white_pixels = 0usize;
    for y in 92..=108u32 {
        for x in 92..=108u32 {
            let p = out.get_pixel(x, y);
            if p[0] > 180 && p[1] > 180 && p[2] > 180 {
                white_pixels += 1;
            }
        }
    }
    assert!(white_pixels >= 8);
}

#[test]
fn scale_coords_scales_positions_and_thickness() {
    let mut arrow = Annotation::Arrow {
        start: Pos2::new(10.0, 20.0),
        end: Pos2::new(30.0, 40.0),
        color: Color32::RED,
        thickness: 4.0,
        dashed: false,
    };
    arrow.scale_coords(2.0);
    match arrow {
        Annotation::Arrow {
            start,
            end,
            thickness,
            ..
        } => {
            assert_eq!(start, Pos2::new(20.0, 40.0));
            assert_eq!(end, Pos2::new(60.0, 80.0));
            assert_eq!(thickness, 8.0);
        }
        _ => unreachable!(),
    }
}

#[test]
fn golden_arrow_renders_shaft_and_arrowhead() {
    let bg = Rgba([20, 20, 30, 255]);
    let src = RgbaImage::from_pixel(80, 80, bg);
    let anns = vec![Annotation::Arrow {
        start: Pos2::new(10.0, 40.0),
        end: Pos2::new(70.0, 40.0),
        color: Color32::from_rgb(255, 0, 0),
        thickness: 4.0,
        dashed: false,
    }];
    let out = render_export(
        &src,
        Rect::from_min_max(Pos2::ZERO, Pos2::new(80.0, 80.0)),
        1.0,
        &anns,
    );

    let mid = out.get_pixel(40, 40);
    assert!(mid[0] > 230 && mid[1] < 30 && mid[2] < 30, "mid={mid:?}");

    let tip = out.get_pixel(68, 40);
    assert!(tip[0] > 200, "tip={tip:?}");

    let wing_hits = (30..39)
        .flat_map(|y| (50..70).map(move |x| (x, y)))
        .filter(|&(x, y)| out.get_pixel(x, y)[0] > 180)
        .count();
    assert!(wing_hits >= 5, "wing_hits={wing_hits}");
    assert_eq!(*out.get_pixel(5, 5), bg);
}

#[test]
fn golden_gaussian_blur_smooths_sharp_edge() {
    let mut src = RgbaImage::new(100, 60);
    for y in 0..60 {
        for x in 0..100 {
            let c = if x < 50 {
                Rgba([0, 0, 0, 255])
            } else {
                Rgba([255, 255, 255, 255])
            };
            src.put_pixel(x, y, c);
        }
    }
    let anns = vec![Annotation::Blur {
        rect: Rect::from_min_max(Pos2::new(20.0, 10.0), Pos2::new(80.0, 50.0)),
        radius: 8.0,
        pixelate: false,
    }];
    let out = render_export(
        &src,
        Rect::from_min_max(Pos2::ZERO, Pos2::new(100.0, 60.0)),
        1.0,
        &anns,
    );
    let seam_left = out.get_pixel(47, 30)[0];
    let seam_right = out.get_pixel(52, 30)[0];
    assert!(seam_left > 15 && seam_left < 200, "seam_left={seam_left}");
    assert!(
        seam_right > 55 && seam_right < 245,
        "seam_right={seam_right}"
    );
    assert_eq!(*out.get_pixel(5, 30), Rgba([0, 0, 0, 255]));
    assert_eq!(*out.get_pixel(95, 30), Rgba([255, 255, 255, 255]));
}

#[test]
fn golden_marker_uniform_alpha_without_joint_seams() {
    let src = RgbaImage::from_pixel(100, 100, Rgba([255, 255, 255, 255]));
    let anns = vec![Annotation::Marker {
        points: vec![
            Pos2::new(20.0, 50.0),
            Pos2::new(50.0, 50.0),
            Pos2::new(50.0, 80.0),
        ],
        color: Color32::from_rgb(0, 0, 255),
        thickness: 5.0,
        dashed: false,
    }];
    let out = render_export(
        &src,
        Rect::from_min_max(Pos2::ZERO, Pos2::new(100.0, 100.0)),
        1.0,
        &anns,
    );
    let seg_mid = *out.get_pixel(35, 50);
    let joint = *out.get_pixel(50, 50);
    assert_eq!(seg_mid, joint, "marker joint must not double-darken");
    assert!(joint[0] < 200 && joint[2] == 255, "joint={joint:?}");
}

#[test]
fn golden_z_order_blur_then_stroke_stays_crisp() {
    let src = RgbaImage::from_pixel(100, 100, Rgba([30, 30, 30, 255]));
    let anns = vec![
        Annotation::Line {
            start: Pos2::new(10.0, 40.0),
            end: Pos2::new(90.0, 40.0),
            color: Color32::from_rgb(255, 0, 0),
            thickness: 6.0,
            dashed: false,
        },
        Annotation::Blur {
            rect: Rect::from_min_max(Pos2::new(20.0, 20.0), Pos2::new(80.0, 80.0)),
            radius: 8.0,
            pixelate: false,
        },
        Annotation::Line {
            start: Pos2::new(10.0, 60.0),
            end: Pos2::new(90.0, 60.0),
            color: Color32::from_rgb(0, 255, 0),
            thickness: 4.0,
            dashed: false,
        },
    ];
    let out = render_export(
        &src,
        Rect::from_min_max(Pos2::ZERO, Pos2::new(100.0, 100.0)),
        1.0,
        &anns,
    );
    let red_blurred = out.get_pixel(50, 40);
    let green_crisp = out.get_pixel(50, 60);
    assert!(
        red_blurred[0] < 200,
        "red line before blur must be softened: {red_blurred:?}"
    );
    assert!(
        green_crisp[1] > 230 && green_crisp[0] < 30,
        "green line after blur must remain crisp: {green_crisp:?}"
    );
}

#[test]
fn golden_text_and_step_render_visible_glyphs() {
    let bg = Rgba([15, 20, 30, 255]);
    let src = RgbaImage::from_pixel(160, 100, bg);
    let anns = vec![
        Annotation::Text {
            pos: Pos2::new(70.0, 45.0),
            text: "ABC".to_string(),
            color: Color32::WHITE,
            size: 20.0,
            arrow_to: Some(Pos2::new(20.0, 80.0)),
            thickness: 3.0,
            placement: TextPlacement::LeftTop,
            font: TextFont::Roboto,
            box_size: Some(Vec2::new(120.0, 60.0)),
        },
        Annotation::Step {
            pos: Pos2::new(135.0, 75.0),
            number: 7,
            color: Color32::from_rgb(20, 180, 170),
            radius: 13.0,
        },
    ];
    let out = render_export(
        &src,
        Rect::from_min_max(Pos2::ZERO, Pos2::new(160.0, 100.0)),
        1.0,
        &anns,
    );
    let lit_pixels = (0..100)
        .flat_map(|y| (0..160).map(move |x| (x, y)))
        .filter(|&(x, y)| *out.get_pixel(x, y) != bg)
        .count();
    assert!(lit_pixels > 150, "lit_pixels={lit_pixels}");
}

#[test]
fn dashed_polyline_splitting_and_tight_stride() {
    let (dash_len, gap_len) = dash_params(4.0, false);
    assert!(dash_len >= 4.5 && gap_len > dash_len);

    let dashes = sample_dashed_polyline(
        &[Pos2::new(0.0, 0.0), Pos2::new(50.0, 0.0)],
        10.0,
        10.0,
    );
    assert_eq!(dashes.len(), 3);
    assert_eq!(dashes[0], vec![Pos2::new(0.0, 0.0), Pos2::new(10.0, 0.0)]);
    assert_eq!(dashes[1], vec![Pos2::new(20.0, 0.0), Pos2::new(30.0, 0.0)]);
    assert_eq!(dashes[2], vec![Pos2::new(40.0, 0.0), Pos2::new(50.0, 0.0)]);

    let single = sample_dashed_polyline(&[Pos2::new(5.0, 7.0)], 10.0, 10.0);
    assert_eq!(single, vec![vec![Pos2::new(5.0, 7.0)]]);
}

#[test]
fn golden_dashed_strokes_leave_visible_gaps_and_uniform_marker_alpha() {
    let bg = Rgba([255, 255, 255, 255]);
    let src = RgbaImage::from_pixel(140, 140, bg);
    let anns = vec![
        Annotation::Line {
            start: Pos2::new(10.0, 20.0),
            end: Pos2::new(130.0, 20.0),
            color: Color32::from_rgb(255, 0, 0),
            thickness: 4.0,
            dashed: true,
        },
        Annotation::Arrow {
            start: Pos2::new(10.0, 50.0),
            end: Pos2::new(130.0, 50.0),
            color: Color32::from_rgb(0, 200, 0),
            thickness: 4.0,
            dashed: true,
        },
        Annotation::Pen {
            points: vec![
                Pos2::new(10.0, 80.0),
                Pos2::new(70.0, 80.0),
                Pos2::new(130.0, 80.0),
            ],
            color: Color32::from_rgb(0, 140, 255),
            thickness: 4.0,
            dashed: true,
        },
        Annotation::Marker {
            points: vec![Pos2::new(10.0, 115.0), Pos2::new(130.0, 115.0)],
            color: Color32::from_rgb(0, 0, 255),
            thickness: 3.0,
            dashed: true,
        },
    ];
    let out = render_export(
        &src,
        Rect::from_min_max(Pos2::ZERO, Pos2::new(140.0, 140.0)),
        1.0,
        &anns,
    );
    for (label, y) in [("line", 20u32), ("arrow", 50), ("pen", 80), ("marker", 115)] {
        let hit = (15..120).filter(|&x| *out.get_pixel(x, y) != bg).count();
        let gap = (15..120).filter(|&x| *out.get_pixel(x, y) == bg).count();
        assert!(hit > 10 && gap > 10, "{label}: hit={hit}, gap={gap}");
    }
    // Arrowhead tip remains solid green
    assert!(out.get_pixel(128, 50)[1] > 180 && out.get_pixel(128, 50)[0] < 30);

    // Every lit marker pixel has identical alpha-blended color (no joint double-darkening)
    let marker_colors: Vec<Rgba<u8>> = (15..120)
        .map(|x| *out.get_pixel(x, 115))
        .filter(|p| *p != bg)
        .collect();
    assert!(!marker_colors.is_empty());
    let first = marker_colors[0];
    assert!(marker_colors.iter().all(|&p| p == first));
}

#[test]
fn text_callout_has_two_independent_line_handles() {
    let mut callout = Annotation::Text {
        pos: Pos2::new(100.0, 80.0),
        text: "Note".to_string(),
        color: Color32::WHITE,
        size: 20.0,
        arrow_to: Some(Pos2::new(20.0, 30.0)),
        thickness: 4.0,
        placement: TextPlacement::LeftTop,
        font: TextFont::Roboto,
        box_size: None,
    };
    let cps = callout.control_points();
    assert_eq!(cps.len(), 6);
    assert_eq!(cps[5], Pos2::new(20.0, 30.0));
    let init_layout = text_box_and_content_rects(
        Pos2::new(100.0, 80.0),
        "Note",
        20.0,
        TextPlacement::LeftTop,
        TextFont::Roboto,
        None,
    );
    assert_eq!(cps[4], init_layout.content_rect.center());
    for cp in &cps {
        assert!(callout.bounding_rect().contains(*cp));
    }

    // Center handle (4) moves text card without moving arrow tip (5)
    let target_cp4 = Pos2::new(200.0, 140.0);
    callout.move_control_point(4, target_cp4);
    let after_move_text = callout.control_points();
    assert_eq!(after_move_text.len(), 6);
    assert!((after_move_text[4].x - target_cp4.x).abs() < 0.01);
    assert!((after_move_text[4].y - target_cp4.y).abs() < 0.01);
    assert_eq!(after_move_text[5], Pos2::new(20.0, 30.0));

    // Arrow tip handle (5) moves arrow_to without moving pos
    let pos_before = match &callout {
        Annotation::Text { pos, .. } => *pos,
        _ => unreachable!(),
    };
    callout.move_control_point(5, Pos2::new(45.0, 65.0));
    match &callout {
        Annotation::Text { pos, arrow_to, .. } => {
            assert_eq!(*pos, pos_before);
            assert_eq!(*arrow_to, Some(Pos2::new(45.0, 65.0)));
        }
        _ => unreachable!(),
    }

    // Plain text has 4 box corners + center handle (5 handles total) and resizes box cleanly
    let mut plain = Annotation::Text {
        pos: Pos2::new(10.0, 10.0),
        text: "Plain wrapping text sample".to_string(),
        color: Color32::WHITE,
        size: 20.0,
        arrow_to: None,
        thickness: 4.0,
        placement: TextPlacement::LeftTop,
        font: TextFont::Roboto,
        box_size: None,
    };
    let plain_cps = plain.control_points();
    assert_eq!(plain_cps.len(), 5);
    let orig_tl = plain_cps[0];
    plain.move_control_point(2, Pos2::new(orig_tl.x + 120.0, orig_tl.y + 90.0));
    let resized_cps = plain.control_points();
    assert!((resized_cps[0].x - orig_tl.x).abs() < 0.5);
    assert!((resized_cps[0].y - orig_tl.y).abs() < 0.5);
    match &plain {
        Annotation::Text { box_size, .. } => assert!(box_size.is_some()),
        _ => unreachable!(),
    }
}

#[test]
fn rect_corner_radius_matches_gpu_and_cpu_bounds() {
    assert_eq!(rect_corner_radius(4.0, 100.0, 80.0), 4.8);
    assert_eq!(rect_corner_radius(2.0, 100.0, 80.0), 4.0);
    // Clamped to 14.0 upper bound on large rects (shared by GPU & CPU)
    assert_eq!(rect_corner_radius(20.0, 200.0, 200.0), 14.0);
    // Shrinks safely on narrow rects without self-intersection
    assert!((rect_corner_radius(10.0, 12.0, 100.0) - 5.4).abs() < 1e-4);
}

#[test]
fn rounded_text_blur_backdrop_preserves_crisp_outer_corners() {
    let mut src = RgbaImage::new(64, 64);
    for y in 0..64u32 {
        for x in 0..64u32 {
            let v = if (x + y) % 2 == 0 { 10u8 } else { 245u8 };
            src.put_pixel(x, y, Rgba([v, v, v, 255]));
        }
    }
    let mut out = src.clone();
    smooth_blur_rounded_region(&mut out, 4, 4, 60, 60, 10, 12.0);

    // Center pixel inside box is smoothly averaged by 2-pass blur
    let center = out.get_pixel(32, 32)[0];
    assert!(center > 90 && center < 165, "center={center}");

    // Pixel at corner (4, 4) lies inside rect [4..60] but outside 12px rounded corner -> stays exact original
    assert_eq!(*out.get_pixel(4, 4), *src.get_pixel(4, 4));
    assert_eq!(*out.get_pixel(59, 4), *src.get_pixel(59, 4));
}

#[test]
fn antialiased_cpu_rasterization_blends_edges_smoothly() {
    let bg = Rgba([0, 0, 0, 255]);
    let src = RgbaImage::from_pixel(100, 100, bg);
    let anns = vec![Annotation::Ellipse {
        rect: Rect::from_min_max(Pos2::new(20.0, 20.0), Pos2::new(80.0, 80.0)),
        color: Color32::from_rgb(200, 100, 50),
        thickness: 4.0,
        filled: true,
    }];
    let out = render_export(
        &src,
        Rect::from_min_max(Pos2::ZERO, Pos2::new(100.0, 100.0)),
        1.0,
        &anns,
    );

    assert_eq!(*out.get_pixel(50, 50), Rgba([200, 100, 50, 255]));
    let soft_edges = (18..=82)
        .flat_map(|y| (18..=82).map(move |x| (x, y)))
        .filter(|&(x, y)| {
            let r = out.get_pixel(x, y)[0];
            r > 5 && r < 195
        })
        .count();
    assert!(soft_edges >= 12, "expected anti-aliased edge pixels, got {soft_edges}");
}

#[test]
fn dashed_marker_flat_caps_preserve_gap_and_uniform_alpha() {
    let bg = Rgba([255, 255, 255, 255]);
    let src = RgbaImage::from_pixel(180, 60, bg);
    let anns = vec![Annotation::Marker {
        points: vec![Pos2::new(10.0, 30.0), Pos2::new(170.0, 30.0)],
        color: Color32::from_rgb(0, 120, 255),
        thickness: 6.0,
        dashed: true,
    }];
    let (dash_len, gap_len) = dash_params(6.0 * 3.8, true);
    let out = render_export(
        &src,
        Rect::from_min_max(Pos2::ZERO, Pos2::new(180.0, 60.0)),
        1.0,
        &anns,
    );

    // Center of first gap remains untouched background (no protruding round caps)
    let gap_mid_x = (10.0 + dash_len + gap_len * 0.5).round() as u32;
    assert_eq!(*out.get_pixel(gap_mid_x, 30), bg);

    // Centerline pixels across all dashes keep identical alpha blend
    let lit: Vec<Rgba<u8>> = (12..165)
        .map(|x| *out.get_pixel(x, 30))
        .filter(|p| *p != bg)
        .collect();
    assert!(!lit.is_empty());
    assert!(lit.iter().all(|&p| p == lit[0]));
}

#[test]
fn text_callout_anchor_consistent_across_hit_test_and_handles() {
    let pos = Pos2::new(120.0, 100.0);
    let target = Pos2::new(30.0, 40.0);
    let ann = Annotation::Text {
        pos,
        text: "Callout".to_string(),
        color: Color32::WHITE,
        size: 18.0,
        arrow_to: Some(target),
        thickness: 3.0,
        placement: TextPlacement::LeftTop,
        font: TextFont::Roboto,
        box_size: None,
    };
    let layout =
        text_box_and_content_rects(pos, "Callout", 18.0, TextPlacement::LeftTop, TextFont::Roboto, None);
    let anchor = callout_anchor(layout.content_rect, target);
    let midpoint = Pos2::new((anchor.x + target.x) * 0.5, (anchor.y + target.y) * 0.5);

    assert_eq!(ann.control_points().len(), 6);
    assert!(ann.hit_test(anchor));
    assert!(ann.hit_test(midpoint));
}

#[test]
fn arrow_head_len_scales_proportionally_for_hidpi() {
    let base = arrow_head_len(4.0, 1.0, 200.0);
    let hidpi = arrow_head_len(4.0 * 2.0, 2.0, 400.0);
    assert!((hidpi - base * 2.0).abs() < 1e-4, "base={base}, hidpi={hidpi}");
}

#[test]
fn thin_stroke_and_step_border_export_accurately() {
    let bg = Rgba([0, 0, 0, 255]);
    let src = RgbaImage::from_pixel(100, 100, bg);
    let anns = vec![
        Annotation::Line {
            start: Pos2::new(10.0, 20.0),
            end: Pos2::new(90.0, 20.0),
            color: Color32::WHITE,
            thickness: 1.5,
            dashed: false,
        },
        Annotation::Step {
            pos: Pos2::new(50.0, 65.0),
            number: 1,
            color: Color32::from_rgb(10, 40, 200),
            radius: 10.0,
        },
    ];
    let out = render_export(
        &src,
        Rect::from_min_max(Pos2::ZERO, Pos2::new(100.0, 100.0)),
        1.0,
        &anns,
    );

    // 1.5px line centered on y=20.0 straddles pixels y=19 and y=20 equally (0.75 AA coverage each -> ~191)
    assert_eq!(out.get_pixel(50, 19)[0], 191);
    assert_eq!(out.get_pixel(50, 20)[0], 191);
    assert_eq!(out.get_pixel(50, 22)[0], 0);

    // Step outer black rim matches 0.75 * scale centered 1.5px border (at dx=12px it is background)
    assert_eq!(*out.get_pixel(62, 65), bg);
}

#[test]
fn step_renders_black_border_and_black_digits_on_colors() {
    let bg = Rgba([220, 220, 220, 255]);
    let src = RgbaImage::from_pixel(120, 60, bg);
    let anns = vec![
        Annotation::Step {
            pos: Pos2::new(30.0, 30.0),
            number: 1,
            color: Color32::from_rgb(255, 45, 85),
            radius: 14.0,
        },
        Annotation::Step {
            pos: Pos2::new(85.0, 30.0),
            number: 2,
            color: Color32::from_rgb(10, 12, 16),
            radius: 14.0,
        },
    ];
    let out = render_export(
        &src,
        Rect::from_min_max(Pos2::ZERO, Pos2::new(120.0, 60.0)),
        1.0,
        &anns,
    );

    // Outer rim on pink step at r=14.5px (y=15, pixel center 15.5) is dark/black (not white)
    let rim = out.get_pixel(30, 15);
    assert!(
        rim[0] < 130 && rim[1] < 130 && rim[2] < 130,
        "expected dark/black rim on pink step, got {rim:?}"
    );
    // Digit pixels inside pink step are dark/black
    let dark_digit_hits = (24..=36)
        .flat_map(|y| (24..=36).map(move |x| (x, y)))
        .filter(|&(x, y)| {
            let p = out.get_pixel(x, y);
            p[0] < 40 && p[1] < 40 && p[2] < 40
        })
        .count();
    assert!(dark_digit_hits >= 5, "expected black digit on pink step");

    // Near-black step keeps legible white digit
    let white_digit_hits = (24..=36)
        .flat_map(|y| (79..=91).map(move |x| (x, y)))
        .filter(|&(x, y)| {
            let p = out.get_pixel(x, y);
            p[0] > 200 && p[1] > 200 && p[2] > 200
        })
        .count();
    assert!(white_digit_hits >= 5, "expected white digit on near-black step");
}

#[test]
fn self_overlapping_marker_is_single_layer_while_two_strokes_stack() {
    let bg = Rgba([255, 255, 255, 255]);
    let src = RgbaImage::from_pixel(120, 120, bg);
    let single = vec![Annotation::Marker {
        points: vec![
            Pos2::new(20.0, 60.0),
            Pos2::new(90.0, 60.0),
            Pos2::new(40.0, 60.0),
        ],
        color: Color32::from_rgb(0, 0, 255),
        thickness: 5.0,
        dashed: false,
    }];
    let out_single = render_export(
        &src,
        Rect::from_min_max(Pos2::ZERO, Pos2::new(120.0, 120.0)),
        1.0,
        &single,
    );
    let p_once = *out_single.get_pixel(25, 60);
    let p_overlap = *out_single.get_pixel(55, 60);
    assert_eq!(p_once, p_overlap);

    let two = vec![
        Annotation::Marker {
            points: vec![Pos2::new(20.0, 60.0), Pos2::new(90.0, 60.0)],
            color: Color32::from_rgb(0, 0, 255),
            thickness: 5.0,
            dashed: false,
        },
        Annotation::Marker {
            points: vec![Pos2::new(40.0, 60.0), Pos2::new(70.0, 60.0)],
            color: Color32::from_rgb(0, 0, 255),
            thickness: 5.0,
            dashed: false,
        },
    ];
    let out_two = render_export(
        &src,
        Rect::from_min_max(Pos2::ZERO, Pos2::new(120.0, 120.0)),
        1.0,
        &two,
    );
    assert!(out_two.get_pixel(55, 60)[0] < p_once[0]);
}

#[test]
fn tessellate_polylines_aa_caps_match_radius_without_dot_artifacts() {
    let (_, _, bbox) = super::paint::tessellate_polylines_aa(
        &[vec![Pos2::new(20.0, 50.0), Pos2::new(120.0, 50.0)]],
        10.0,
        true,
        1.0,
    );
    assert!((bbox.min.x - 14.5).abs() < 0.1);
    assert!((bbox.max.x - 125.5).abs() < 0.1);
    assert!((bbox.min.y - 44.5).abs() < 0.1);
    assert!((bbox.max.y - 55.5).abs() < 0.1);
}

#[test]
fn paint_annotations_headless_emits_dashed_segments_and_callout_handles() {
    use std::sync::Arc;

    let ctx = egui::Context::default();
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert(
        "roboto_test".to_owned(),
        Arc::new(egui::FontData::from_static(ROBOTO_FONT_BYTES)),
    );
    fonts.families.insert(
        egui::FontFamily::Name(TextFont::Roboto.egui_family().into()),
        vec!["roboto_test".to_owned()],
    );
    ctx.set_fonts(fonts);

    let anns = vec![
        Annotation::Line {
            start: Pos2::new(10.0, 20.0),
            end: Pos2::new(130.0, 20.0),
            color: Color32::RED,
            thickness: 4.0,
            dashed: true,
        },
        Annotation::Text {
            pos: Pos2::new(160.0, 90.0),
            text: "Callout".to_string(),
            color: Color32::WHITE,
            size: 18.0,
            arrow_to: Some(Pos2::new(60.0, 60.0)),
            thickness: 3.0,
            placement: TextPlacement::LeftTop,
            font: TextFont::Roboto,
            box_size: None,
        },
    ];

    let empty_blurs = std::collections::HashMap::new();
    let full_output = ctx.run(egui::RawInput::default(), |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            paint_annotations(
                ui.painter(),
                &anns,
                Some(1),
                None,
                Vec2::ZERO,
                2.0,
                &empty_blurs,
                Color32::from_rgb(94, 234, 212),
                None,
                Rect::EVERYTHING,
            );
        });
    });

    // At least: dashed segments (>2), text pill + arrow + text, selection rect + 2x2 handle circles
    assert!(
        full_output.shapes.len() >= 11,
        "expected >= 11 GPU shapes, got {}",
        full_output.shapes.len()
    );
}

#[test]
fn paint_vs_raster_parity_all_tools() {
    use std::sync::Arc;

    let ctx = egui::Context::default();
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert(
        "roboto_parity".to_owned(),
        Arc::new(egui::FontData::from_static(ROBOTO_FONT_BYTES)),
    );
    fonts.families.insert(
        egui::FontFamily::Name(TextFont::Roboto.egui_family().into()),
        vec!["roboto_parity".to_owned()],
    );
    ctx.set_fonts(fonts);

    let mut src = RgbaImage::new(200, 200);
    for y in 0..200u32 {
        for x in 0..200u32 {
            let c = if (x / 4 + y / 4) % 2 == 0 {
                Rgba([20, 25, 35, 255])
            } else {
                Rgba([60, 75, 95, 255])
            };
            src.put_pixel(x, y, c);
        }
    }
    let bounds = Rect::from_min_size(Pos2::ZERO, Vec2::new(200.0, 200.0));

    let cases: Vec<(&str, Annotation, f32)> = vec![
        (
            "pen",
            Annotation::Pen {
                points: vec![Pos2::new(30.0, 40.0), Pos2::new(150.0, 120.0)],
                color: Color32::RED,
                thickness: 4.0,
                dashed: false,
            },
            4.0,
        ),
        (
            "marker",
            Annotation::Marker {
                points: vec![Pos2::new(35.0, 60.0), Pos2::new(160.0, 60.0)],
                color: Color32::YELLOW,
                thickness: 4.0,
                dashed: false,
            },
            4.0,
        ),
        (
            "marker_dashed",
            Annotation::Marker {
                points: vec![Pos2::new(35.0, 60.0), Pos2::new(160.0, 60.0)],
                color: Color32::YELLOW,
                thickness: 4.0,
                dashed: true,
            },
            4.0,
        ),
        (
            "line",
            Annotation::Line {
                start: Pos2::new(25.0, 30.0),
                end: Pos2::new(170.0, 140.0),
                color: Color32::GREEN,
                thickness: 4.0,
                dashed: false,
            },
            4.0,
        ),
        (
            "arrow",
            Annotation::Arrow {
                start: Pos2::new(30.0, 100.0),
                end: Pos2::new(170.0, 100.0),
                color: Color32::RED,
                thickness: 4.0,
                dashed: false,
            },
            4.0,
        ),
        (
            "arrow_dashed",
            Annotation::Arrow {
                start: Pos2::new(30.0, 120.0),
                end: Pos2::new(170.0, 120.0),
                color: Color32::LIGHT_BLUE,
                thickness: 4.0,
                dashed: true,
            },
            4.0,
        ),
        (
            "rect",
            Annotation::Rect {
                rect: Rect::from_min_max(Pos2::new(40.0, 40.0), Pos2::new(150.0, 130.0)),
                color: Color32::BLUE,
                thickness: 4.0,
                filled: false,
            },
            4.0,
        ),
        (
            "ellipse",
            Annotation::Ellipse {
                rect: Rect::from_min_max(Pos2::new(40.0, 50.0), Pos2::new(160.0, 150.0)),
                color: Color32::WHITE,
                thickness: 4.0,
                filled: false,
            },
            4.0,
        ),
        (
            "step",
            Annotation::Step {
                pos: Pos2::new(100.0, 100.0),
                number: 3,
                color: Color32::from_rgb(20, 180, 170),
                radius: 14.0,
            },
            4.0,
        ),
        (
            "text_callout",
            Annotation::Text {
                pos: Pos2::new(110.0, 60.0),
                text: "Note".to_string(),
                color: Color32::WHITE,
                size: 18.0,
                arrow_to: Some(Pos2::new(40.0, 140.0)),
                thickness: 3.0,
                placement: TextPlacement::LeftTop,
                font: TextFont::Roboto,
                box_size: None,
            },
            7.0,
        ),
    ];

    let empty_blurs = std::collections::HashMap::new();
    for (name, ann, tol) in cases {
        let single = [ann];
        let raw_input = egui::RawInput {
            screen_rect: Some(bounds),
            ..Default::default()
        };
        let full_output = ctx.run(raw_input, |ctx| {
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE)
                .show(ctx, |ui| {
                    paint_annotations(
                        ui.painter(),
                        &single,
                        None,
                        None,
                        Vec2::ZERO,
                        1.0,
                        &empty_blurs,
                        Color32::from_rgb(94, 234, 212),
                        None,
                        bounds,
                    );
                });
        });
        let clipped = ctx.tessellate(full_output.shapes, full_output.pixels_per_point);
        let mut gpu_bbox = Rect::NOTHING;
        for prim in clipped {
            if let egui::epaint::Primitive::Mesh(mesh) = prim.primitive {
                for v in &mesh.vertices {
                    gpu_bbox.extend_with(v.pos);
                }
            }
        }
        assert!(gpu_bbox.is_positive(), "{name}: GPU emitted empty mesh");

        let out = render_export(&src, bounds, 1.0, &single);
        let mut cpu_bbox = Rect::NOTHING;
        for y in 0..200u32 {
            for x in 0..200u32 {
                if out.get_pixel(x, y) != src.get_pixel(x, y) {
                    cpu_bbox.extend_with(Pos2::new(x as f32, y as f32));
                }
            }
        }
        assert!(cpu_bbox.is_positive(), "{name}: CPU raster emitted no pixels");

        assert!(
            (gpu_bbox.min.x - cpu_bbox.min.x).abs() <= tol
                && (gpu_bbox.min.y - cpu_bbox.min.y).abs() <= tol
                && (gpu_bbox.max.x - cpu_bbox.max.x).abs() <= tol
                && (gpu_bbox.max.y - cpu_bbox.max.y).abs() <= tol,
            "{name}: GPU bbox {gpu_bbox:?} vs CPU bbox {cpu_bbox:?} exceeded tol {tol}"
        );
    }
}

#[test]
fn bake_text_blur_patch_crops_and_smooths_only_target_region() {
    let mut checker = RgbaImage::new(80, 60);
    for y in 0..60 {
        for x in 0..80 {
            let v = if (x + y) % 2 == 0 { 0 } else { 200 };
            checker.put_pixel(x, y, Rgba([v, v, v, 255]));
        }
    }
    let patch = bake_text_blur_patch(
        &checker,
        Rect::from_min_max(Pos2::new(10.0, 10.0), Pos2::new(50.0, 34.0)),
        1.0,
        &[],
    );
    assert_eq!(patch.size, [40, 24]);
    let center = patch.pixels[patch.size[0] * 12 + 20];
    assert!((center.r() as i32 - 100).abs() <= 15, "got {center:?}");
}

#[test]
fn text_renders_clean_without_drop_shadow() {
    let white = Rgba([255, 255, 255, 255]);
    let src = RgbaImage::from_pixel(320, 120, white);
    let anns = vec![Annotation::Text {
        pos: Pos2::new(40.0, 30.0),
        text: "ось тут".to_string(),
        color: Color32::from_rgb(0, 120, 255),
        size: 36.0,
        arrow_to: None,
        thickness: 8.0,
        placement: TextPlacement::LeftTop,
        font: TextFont::Roboto,
        box_size: None,
    }];
    let out = render_export(
        &src,
        Rect::from_min_size(Pos2::ZERO, Vec2::new(320.0, 120.0)),
        1.0,
        &anns,
    );

    let mut tinted = 0usize;
    for y in 0..120u32 {
        for x in 0..320u32 {
            let p = *out.get_pixel(x, y);
            if p != white {
                tinted += 1;
                // Pure white-to-blue blend always keeps B == 255 and R <= G <= B;
                // any dark/gray drop shadow would pull B below 255.
                assert_eq!(
                    p[2], 255,
                    "unexpected dark shadow pixel at ({x},{y}): {p:?}"
                );
                assert!(
                    p[0] <= p[1] && p[1] <= p[2],
                    "non-blue pixel at ({x},{y}): {p:?}"
                );
            }
        }
    }
    assert!(tinted > 100, "expected rendered text pixels, got {tinted}");
}

#[test]
fn text_blur_tightly_wraps_glyph_pixels_for_all_placements_and_fonts() {
    let placements = [
        TextPlacement::LeftTop,
        TextPlacement::CenterTop,
        TextPlacement::RightTop,
        TextPlacement::RightCenter,
        TextPlacement::RightBottom,
        TextPlacement::CenterBottom,
        TextPlacement::LeftBottom,
        TextPlacement::LeftCenter,
    ];
    let mut checker = RgbaImage::new(640, 260);
    for y in 0..260u32 {
        for x in 0..640u32 {
            let v = if (x + y) % 2 == 0 { 20u8 } else { 220u8 };
            checker.put_pixel(x, y, Rgba([v, v, v, 255]));
        }
    }
    let bounds = Rect::from_min_size(Pos2::ZERO, Vec2::new(640.0, 260.0));
    let text_color = Color32::from_rgb(0, 255, 0);

    for font in TextFont::ALL {
        for &placement in &placements {
            let size = 34.0_f32;
            let ann = Annotation::Text {
                pos: Pos2::new(320.0, 130.0),
                text: "ілшумишушоиш".to_string(),
                color: text_color,
                size,
                arrow_to: None,
                thickness: 9.0,
                placement,
                font,
                box_size: None,
            };
            let out = render_export(&checker, bounds, 1.0, std::slice::from_ref(&ann));

            let mut text_bbox = Rect::NOTHING;
            let mut blur_bbox = Rect::NOTHING;
            for y in 0..260u32 {
                for x in 0..640u32 {
                    let p = *out.get_pixel(x, y);
                    let s = *checker.get_pixel(x, y);
                    if p != s {
                        let pt = Pos2::new(x as f32, y as f32);
                        blur_bbox.extend_with(pt);
                        // Green text pixels have G clearly above R and B; grayscale blur has R == G == B.
                        if p[1] as i32 - p[0] as i32 > 15 {
                            text_bbox.extend_with(pt);
                        }
                    }
                }
            }
            assert!(
                text_bbox.is_positive() && blur_bbox.is_positive(),
                "font={font:?} placement={placement:?}: missing text or blur"
            );

            let pad_x = (size * 0.22).clamp(6.0, 12.0);
            let pad_y = (size * 0.18).clamp(5.0, 10.0);
            let left_m = text_bbox.min.x - blur_bbox.min.x;
            let right_m = blur_bbox.max.x - text_bbox.max.x;
            let top_m = text_bbox.min.y - blur_bbox.min.y;
            let bot_m = blur_bbox.max.y - text_bbox.max.y;

            assert!(
                (left_m - pad_x).abs() <= 2.5 && (right_m - pad_x).abs() <= 2.5,
                "font={font:?} placement={placement:?}: horizontal margins ({left_m:.1}, {right_m:.1}) drifted from expected pad_x={pad_x:.1}"
            );
            assert!(
                (top_m - pad_y).abs() <= 2.5 && (bot_m - pad_y).abs() <= 2.5,
                "font={font:?} placement={placement:?}: vertical margins ({top_m:.1}, {bot_m:.1}) drifted from expected pad_y={pad_y:.1}"
            );
        }
    }
}

#[test]
fn text_gpu_vs_cpu_parity_across_placements_and_fonts() {
    use std::sync::Arc;

    let placements = [
        TextPlacement::LeftTop,
        TextPlacement::CenterTop,
        TextPlacement::RightTop,
        TextPlacement::RightCenter,
        TextPlacement::RightBottom,
        TextPlacement::CenterBottom,
        TextPlacement::LeftBottom,
        TextPlacement::LeftCenter,
    ];
    let fonts_to_test = [
        TextFont::Roboto,
        TextFont::Arial,
        TextFont::TimesNewRoman,
        TextFont::SanFrancisco,
        TextFont::CourierNew,
        TextFont::GostTypeAU,
    ];

    let ctx = egui::Context::default();
    let mut font_defs = egui::FontDefinitions::default();
    font_defs.font_data.insert(
        "roboto_m3".to_owned(),
        Arc::new(egui::FontData::from_static(ROBOTO_FONT_BYTES)),
    );
    for tf in fonts_to_test {
        let fam = egui::FontFamily::Name(tf.egui_family().into());
        if tf == TextFont::Roboto {
            font_defs
                .families
                .entry(fam)
                .or_default()
                .push("roboto_m3".to_owned());
        } else if let Some(fd) = tf.cached_egui_font_data() {
            let key = tf.egui_family().to_owned();
            font_defs.font_data.insert(key.clone(), fd);
            font_defs.families.entry(fam).or_default().push(key);
        } else {
            font_defs
                .families
                .entry(fam)
                .or_default()
                .push("roboto_m3".to_owned());
        }
    }
    ctx.set_fonts(font_defs);

    let mut checker = RgbaImage::new(640, 260);
    for y in 0..260u32 {
        for x in 0..640u32 {
            let v = if (x / 4 + y / 4) % 2 == 0 { 25u8 } else { 85u8 };
            checker.put_pixel(x, y, Rgba([v, v, v, 255]));
        }
    }
    let bounds = Rect::from_min_size(Pos2::ZERO, Vec2::new(640.0, 260.0));
    let empty_blurs = std::collections::HashMap::new();

    for tf in fonts_to_test {
        for &placement in &placements {
            let ann = Annotation::Text {
                pos: Pos2::new(320.0, 130.0),
                text: "ілшумишушоиш\nДругий рядок".to_string(),
                color: Color32::WHITE,
                size: 28.0,
                arrow_to: None,
                thickness: 6.0,
                placement,
                font: tf,
                box_size: None,
            };
            let single = [ann];
            let raw_input = egui::RawInput {
                screen_rect: Some(bounds),
                ..Default::default()
            };
            let full_output = ctx.run(raw_input, |ctx| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ctx, |ui| {
                        paint_annotations(
                            ui.painter(),
                            &single,
                            None,
                            None,
                            Vec2::ZERO,
                            1.0,
                            &empty_blurs,
                            Color32::from_rgb(94, 234, 212),
                            None,
                            bounds,
                        );
                    });
            });
            let clipped = ctx.tessellate(full_output.shapes, full_output.pixels_per_point);
            let mut gpu_bbox = Rect::NOTHING;
            for prim in clipped {
                if let egui::epaint::Primitive::Mesh(mesh) = prim.primitive {
                    for v in &mesh.vertices {
                        gpu_bbox.extend_with(v.pos);
                    }
                }
            }
            let out = render_export(&checker, bounds, 1.0, &single);
            let mut cpu_bbox = Rect::NOTHING;
            for y in 0..260u32 {
                for x in 0..640u32 {
                    if out.get_pixel(x, y) != checker.get_pixel(x, y) {
                        cpu_bbox.extend_with(Pos2::new(x as f32, y as f32));
                    }
                }
            }
            assert!(
                (gpu_bbox.min.x - cpu_bbox.min.x).abs() <= 3.0
                    && (gpu_bbox.min.y - cpu_bbox.min.y).abs() <= 3.0
                    && (gpu_bbox.max.x - cpu_bbox.max.x).abs() <= 3.0
                    && (gpu_bbox.max.y - cpu_bbox.max.y).abs() <= 3.0,
                "font={tf:?} placement={placement:?}: GPU {gpu_bbox:?} vs CPU {cpu_bbox:?}"
            );
        }
    }
}

#[test]
fn simplify_rdp_preserves_corners_and_reduces_collinear_points() {
    let mut pts = Vec::new();
    for i in 0..=20 {
        pts.push(Pos2::new(i as f32 * 5.0, 0.1 * ((i % 2) as f32)));
    }
    for i in 1..=20 {
        pts.push(Pos2::new(100.0, i as f32 * 5.0));
    }
    let simplified = super::simplify_rdp(&pts, 0.85);
    assert_eq!(simplified.first().copied(), Some(pts[0]));
    assert_eq!(simplified.last().copied(), Some(*pts.last().unwrap()));
    assert!(simplified.len() <= 5, "expected <=5 pts, got {}", simplified.len());
    assert!(simplified.iter().any(|p| (p.x - 100.0).abs() < 1.0 && p.y.abs() < 1.0));
}

#[test]
fn roboto_subset_covers_all_ui_non_ascii_chars() {
    use ab_glyph::{Font, FontArc};
    let font = FontArc::try_from_slice(ROBOTO_FONT_BYTES).expect("Roboto subset loads cleanly");
    for ch in ['Ї', 'Є', 'І', 'ł', 'ß', 'İ', 'ğ', '×', '•', '—', '…'] {
        assert_ne!(
            font.glyph_id(ch).0,
            0,
            "Roboto subset missing glyph for '{ch}' (U+{:04X})",
            ch as u32
        );
    }
}

#[test]
fn ruler_tool_code_and_annotation_mechanics() {
    assert_eq!(Tool::from_code(Tool::Ruler.code()), Tool::Ruler);

    let mut ann = Annotation::Ruler {
        start: Pos2::new(20.0, 40.0),
        end: Pos2::new(120.0, 40.0),
        color: Color32::from_rgb(255, 80, 80),
        font_size: ruler_font_size_for_thickness(5.0),
        label: "100 px".to_string(),
        mode: RulerMode::Pixels,
    };

    assert_eq!(ann.control_points(), vec![Pos2::new(20.0, 40.0), Pos2::new(120.0, 40.0)]);
    assert!(ann.hit_test(Pos2::new(70.0, 40.0)));
    assert!(ann.hit_test(Pos2::new(20.0, 40.0)));
    assert!(!ann.hit_test(Pos2::new(200.0, 200.0)));

    ann.move_control_point(1, Pos2::new(220.0, 40.0));
    assert_eq!(ann.control_points()[1], Pos2::new(220.0, 40.0));

    ann.apply_thickness(15.0);
    if let Annotation::Ruler { font_size, .. } = &ann {
        assert_eq!(*font_size, ruler_font_size_for_thickness(15.0));
    } else {
        panic!("expected Ruler");
    }

    ann.translate(Vec2::new(10.0, -5.0));
    assert_eq!(ann.control_points(), vec![Pos2::new(30.0, 35.0), Pos2::new(230.0, 35.0)]);
}

#[test]
fn format_ruler_label_and_calibration_parser() {
    assert_eq!(
        format_ruler_label(123.6, 3.25, &RulerMode::Pixels, 2, "мм", "см", "in"),
        "124 px"
    );
    assert_eq!(
        format_ruler_label(123.6, 3.256, &RulerMode::Millimeters, 1, "мм", "см", "in"),
        "32.6 мм"
    );
    assert_eq!(
        format_ruler_label(123.6, 3.256, &RulerMode::Centimeters, 1, "мм", "см", "in"),
        "3.3 см"
    );
    assert_eq!(
        format_ruler_label(123.6, 3.256, &RulerMode::Centimeters, 0, "mm", "cm", "in"),
        "3 cm"
    );
    assert_eq!(
        format_ruler_label(123.6, 5.08, &RulerMode::Inches, 2, "mm", "cm", "in"),
        "2.00 in"
    );
    assert_eq!(
        format_ruler_label(
            200.0,
            0.0,
            &RulerMode::Calibrated {
                units_per_px: 0.015,
                unit: "м".to_string(),
            },
            2,
            "мм",
            "см",
            "in",
        ),
        "3.00 м"
    );
    assert_eq!(
        format_ruler_label(
            200.0,
            0.0,
            &RulerMode::Calibrated {
                units_per_px: 0.015,
                unit: String::new(),
            },
            1,
            "mm",
            "cm",
            "in",
        ),
        "3.0"
    );

    assert_eq!(parse_calibration_input(""), CalibrationParse::Reset);
    assert_eq!(parse_calibration_input("0"), CalibrationParse::Reset);
    assert_eq!(parse_calibration_input("0.0 см"), CalibrationParse::Reset);
    assert_eq!(parse_calibration_input("abc"), CalibrationParse::Invalid);
    assert_eq!(
        parse_calibration_input("3"),
        CalibrationParse::Value {
            value: 3.0,
            unit: String::new(),
        }
    );
    assert_eq!(
        parse_calibration_input("3,5 м"),
        CalibrationParse::Value {
            value: 3.5,
            unit: "м".to_string(),
        }
    );
    assert_eq!(
        parse_calibration_input("12.25mm"),
        CalibrationParse::Value {
            value: 12.25,
            unit: "mm".to_string(),
        }
    );
}

#[test]
fn compute_ruler_label_rect_auto_attaches_inside_bounds() {
    let bounds = Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(400.0, 300.0));

    // Horizontal line near top edge -> must flip to Bottom so it stays inside bounds
    let top_line_pill = compute_ruler_label_rect(
        Pos2::new(100.0, 10.0),
        Pos2::new(300.0, 10.0),
        "200 px",
        16.0,
        bounds,
    );
    assert!(bounds.contains_rect(top_line_pill), "pill {top_line_pill:?} escaped {bounds:?}");
    assert!(top_line_pill.top() > 10.0, "expected Bottom placement, got {top_line_pill:?}");

    // Horizontal line in center -> prefers Top
    let mid_line_pill = compute_ruler_label_rect(
        Pos2::new(100.0, 150.0),
        Pos2::new(300.0, 150.0),
        "200 px",
        16.0,
        bounds,
    );
    assert!(bounds.contains_rect(mid_line_pill));
    assert!(mid_line_pill.bottom() < 150.0, "expected Top placement, got {mid_line_pill:?}");

    // Vertical line near right edge -> must flip to Left
    let right_line_pill = compute_ruler_label_rect(
        Pos2::new(390.0, 50.0),
        Pos2::new(390.0, 250.0),
        "200 px",
        16.0,
        bounds,
    );
    assert!(bounds.contains_rect(right_line_pill));
    assert!(right_line_pill.right() < 390.0, "expected Left placement, got {right_line_pill:?}");
}

#[test]
fn render_export_draws_ruler_crosshairs_line_and_label() {
    let mut bg = RgbaImage::from_pixel(240, 160, image::Rgba([20, 20, 20, 255]));
    for y in 0..160u32 {
        for x in 0..240u32 {
            if ((x / 4) + (y / 4)) % 2 == 0 {
                bg.put_pixel(x, y, image::Rgba([80, 90, 110, 255]));
            }
        }
    }
    let sel = Rect::from_min_max(Pos2::ZERO, Pos2::new(240.0, 160.0));
    let ruler = Annotation::Ruler {
        start: Pos2::new(40.0, 80.0),
        end: Pos2::new(200.0, 80.0),
        color: Color32::from_rgb(80, 240, 180),
        font_size: 16.0,
        label: "160 px".to_string(),
        mode: RulerMode::Pixels,
    };
    let out = render_export(&bg, sel, 1.0, &[ruler]);
    let changed = out
        .pixels()
        .zip(bg.pixels())
        .filter(|(a, b)| a != b)
        .count();
    assert!(changed > 200, "expected ruler line, crosshairs, blur and text pixels, got {changed}");
}

#[test]
fn paint_ruler_works_with_base_proportional_fonts_only() {
    let ctx = egui::Context::default();
    crate::render::configure_egui_dark_fonts(&ctx);
    let bounds = Rect::from_min_max(Pos2::ZERO, Pos2::new(320.0, 200.0));
    let ruler = [Annotation::Ruler {
        start: Pos2::new(40.0, 100.0),
        end: Pos2::new(240.0, 100.0),
        color: Color32::from_rgb(80, 240, 180),
        font_size: 17.0,
        label: "200 px".to_string(),
        mode: RulerMode::Pixels,
    }];
    let empty_blurs = std::collections::HashMap::new();
    let full_output = ctx.run(
        egui::RawInput {
            screen_rect: Some(bounds),
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                paint_annotations(
                    ui.painter(),
                    &ruler,
                    None,
                    None,
                    Vec2::ZERO,
                    1.0,
                    &empty_blurs,
                    Color32::from_rgb(94, 234, 212),
                    None,
                    bounds,
                );
            });
        },
    );
    let clipped = ctx.tessellate(full_output.shapes, full_output.pixels_per_point);
    assert!(!clipped.is_empty());
}

#[test]
fn sample_text_replacement_colors_handles_light_dark_and_red_with_grid_noise() {
    // 1. Light bg with dark text and thin blue border noise in the outer ring
    let mut light_img = RgbaImage::from_pixel(120, 60, Rgba([242, 240, 236, 255]));
    for x in 0..120u32 {
        light_img.put_pixel(x, 18, Rgba([40, 110, 220, 255])); // thin blue CAD line
    }
    for y in 26..36u32 {
        for x in 30..80u32 {
            if (x + y) % 3 == 0 {
                light_img.put_pixel(x, y, Rgba([24, 24, 28, 255]));
            }
        }
    }
    let cr = [Rect::from_min_max(Pos2::new(20.0, 20.0), Pos2::new(90.0, 42.0))];
    let (bg, fg) = sample_text_replacement_colors(
        &light_img,
        Pos2::ZERO,
        1.0,
        &cr,
        Color32::BLACK,
        Color32::WHITE,
    );
    assert_eq!(bg, Color32::from_rgb(242, 240, 236));
    assert!(fg.r() < 60 && fg.g() < 60 && fg.b() < 60, "expected dark fg, got {fg:?}");

    // 2. Dark bg with light text
    let mut dark_img = RgbaImage::from_pixel(120, 60, Rgba([24, 26, 32, 255]));
    for y in 25..37u32 {
        for x in 25..85u32 {
            if x % 2 == 0 {
                dark_img.put_pixel(x, y, Rgba([238, 240, 244, 255]));
            }
        }
    }
    let (bg2, fg2) = sample_text_replacement_colors(
        &dark_img,
        Pos2::ZERO,
        1.0,
        &cr,
        Color32::WHITE,
        Color32::BLACK,
    );
    assert_eq!(bg2, Color32::from_rgb(24, 26, 32));
    assert!(fg2.r() > 210 && fg2.g() > 210 && fg2.b() > 210, "expected light fg, got {fg2:?}");

    // 3. White bg with red text
    let mut red_img = RgbaImage::from_pixel(120, 60, Rgba([255, 255, 255, 255]));
    for y in 26..36u32 {
        for x in 28..76u32 {
            if (x + y) % 2 == 0 {
                red_img.put_pixel(x, y, Rgba([210, 30, 30, 255]));
            }
        }
    }
    let (bg3, fg3) = sample_text_replacement_colors(
        &red_img,
        Pos2::ZERO,
        1.0,
        &cr,
        Color32::BLACK,
        Color32::WHITE,
    );
    assert_eq!(bg3, Color32::from_rgb(255, 255, 255));
    assert!(fg3.r() > 180 && fg3.g() < 60 && fg3.b() < 60, "expected red fg, got {fg3:?}");
}

#[test]
fn fit_replacement_text_handles_single_and_multiline() {
    let single = [Rect::from_min_max(Pos2::new(20.0, 30.0), Pos2::new(180.0, 52.0))];
    let (pos_s, box_s, sz_s) = fit_replacement_text("Hello world", &single, false, TextFont::Roboto);
    assert!((22.0..=32.0).contains(&sz_s), "expected ink-calibrated size ~25-30 for 22px box, got {sz_s}");
    assert!(box_s.x >= 160.0);
    assert!((pos_s.x - 20.0).abs() < 1e-3);

    // Regression: 10px tall OCR box for "Scarica ShotCraft-v0.8.0-test.exe" should match ~10px visual height
    let tight_10 = [Rect::from_min_max(Pos2::new(10.0, 20.0), Pos2::new(200.0, 30.0))];
    let (_, tight_box, tight_sz) = fit_replacement_text(
        "Scarica ShotCraft-v0.8.0-test.exe",
        &tight_10,
        false,
        TextFont::Roboto,
    );
    assert!((11.0..=15.0).contains(&tight_sz), "expected size ~13-14 for 10px box, got {tight_sz}");
    let tight_layout = text_box_and_content_rects(
        Pos2::ZERO,
        "Scarica ShotCraft-v0.8.0-test.exe",
        tight_sz,
        TextPlacement::LeftTop,
        TextFont::Roboto,
        Some(tight_box),
    );
    assert!(
        (tight_layout.content_rect.height() - 10.0).abs() <= 1.8,
        "expected ink height close to 10px, got {}",
        tight_layout.content_rect.height()
    );

    let multi = [
        Rect::from_min_max(Pos2::new(20.0, 30.0), Pos2::new(140.0, 50.0)),
        Rect::from_min_max(Pos2::new(20.0, 56.0), Pos2::new(140.0, 76.0)),
    ];
    let (pos_m, box_m, sz_m) = fit_replacement_text(
        "This is a much longer translated paragraph spanning multiple lines inside the box",
        &multi,
        false,
        TextFont::Roboto,
    );
    assert!((pos_m.x - 20.0).abs() < 1e-3);
    assert!(box_m.x >= 120.0);
    assert!((16.0..=26.0).contains(&sz_m), "expected multi-line size to avoid collapsing tiny, got {sz_m}");
}

#[test]
fn render_export_text_replace_covers_old_pixels_and_draws_new_glyphs() {
    let bg = Rgba([245, 245, 245, 255]);
    let old_ink = Rgba([20, 20, 200, 255]);
    let mut src = RgbaImage::from_pixel(260, 100, bg);
    // Old blue text block to be covered
    for y in 36..52u32 {
        for x in 30..150u32 {
            src.put_pixel(x, y, old_ink);
        }
    }
    let cr = vec![Rect::from_min_max(Pos2::new(30.0, 36.0), Pos2::new(150.0, 52.0))];
    let (pos, box_size, size) = fit_replacement_text("Привіт", &cr, false, TextFont::Roboto);
    let ann = Annotation::TextReplace {
        cover_rects: cr,
        pos,
        box_size,
        text: "Привіт".to_string(),
        color: Color32::from_rgb(200, 20, 20),
        bg_color: Color32::from_rgb(245, 245, 245),
        size,
        font: TextFont::Roboto,
    };
    let bounds = Rect::from_min_size(Pos2::ZERO, Vec2::new(260.0, 100.0));
    let out = render_export(&src, bounds, 1.0, &[ann]);

    let remaining_blue = out.pixels().filter(|p| p[2] > 180 && p[0] < 40).count();
    let drawn_red = out.pixels().filter(|p| p[0] > 150 && p[1] < 100 && p[2] < 100).count();
    assert_eq!(remaining_blue, 0, "expected old blue pixels to be covered");
    assert!(drawn_red > 20, "expected new red glyphs to be drawn, got {drawn_red}");
}
