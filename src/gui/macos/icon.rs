//! The Dock icon. winit has no macOS application-icon API, so the embedded
//! PNG is handed to NSApplication directly. Best effort: a failure leaves
//! the default icon rather than aborting startup.
//!
//! `dot`/`count` marks are drawn onto that image at full size rather than
//! sent through `dockTile.badgeLabel` — the system badge only takes text
//! and only ever appears red in the top-right, while the rules pick a
//! color, a corner and a size. Both kinds are drawn the same way and to the
//! same scale as that system badge: a dot is a counter without the digits.

const APP_ICON_PNG: &[u8] = include_bytes!("../../../assets/icon_raw.png");

/// The artwork's own transparent margin inside the embedded PNG, as a
/// fraction of that PNG's edge.
#[cfg(test)]
const ART_INSET: f64 = 0.045;

/// Fraction of the icon's edge between two marks in a row.
const GAP: f64 = 0.02;

/// A mark's outline, as a fraction of its height, when a rule asked for
/// one: it separates the mark from the artwork under it, like a system
/// badge's.
const RING: f64 = 0.12;

/// A count's text height, as a fraction of the mark's height.
const TEXT: f64 = 0.62;

pub fn apply_app_icon() {
    set_badge(&[]);
}

/// Draws `marks` on the app icon. An empty slice restores the plain icon.
///
/// Handing AppKit an icon costs the Dock a rasterization, and the badge is
/// recomputed after every sync pass and every rules change — nearly always
/// to the same marks it already shows. Only a change is drawn.
pub fn set_badge(marks: &[crate::rules::badge::Mark]) {
    use objc2::MainThreadMarker;
    use objc2_app_kit::NSApplication;
    use std::cell::RefCell;

    let Some(mtm) = MainThreadMarker::new() else { return };
    thread_local! {
        static SHOWN: RefCell<Option<Vec<crate::rules::badge::Mark>>> =
            const { RefCell::new(None) };
    }
    let already_shown = SHOWN.with(|shown| {
        let mut shown = shown.borrow_mut();
        if shown.as_deref() == Some(marks) {
            true
        } else {
            *shown = Some(marks.to_vec());
            false
        }
    });
    if already_shown {
        return;
    }
    let Some(image) = badged_image(marks) else { return };
    let application = NSApplication::sharedApplication(mtm);
    unsafe { application.setApplicationIconImage(Some(&image)) };
    // Counts are drawn with the marks now; a label left over from an older
    // run would sit on top of them.
    application.dockTile().setBadgeLabel(None);
}

/// The embedded artwork, at icon-grid size, with the marks drawn over its
/// corners.
fn badged_image(
    marks: &[crate::rules::badge::Mark],
) -> Option<objc2::rc::Retained<objc2_app_kit::NSImage>> {
    use objc2_app_kit::{NSBezierPath, NSColor, NSCompositingOperation, NSImage};
    use objc2_foundation::{NSPoint, NSRect, NSSize};

    let base = base_image()?;
    let size = base.size();
    let marks = marks.to_vec();
    // The handler runs whenever the icon is rasterized, so it owns what it
    // draws rather than borrowing from here.
    let handler = block2::RcBlock::new(move |rect: NSRect| -> objc2::runtime::Bool {
        let edge = rect.size.width.min(rect.size.height);
        base.drawInRect_fromRect_operation_fraction(
            rect,
            NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(0.0, 0.0)),
            NSCompositingOperation::SourceOver,
            1.0,
        );
        for (box_, mark) in mark_rects(&marks, rect.size.width, rect.size.height) {
            let radius = box_.size.height / 2.0;
            let path = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(
                box_, radius, radius,
            );
            let (r, g, b) = mark.style.color;
            let fill = NSColor::colorWithSRGBRed_green_blue_alpha(
                f64::from(r) / 255.0,
                f64::from(g) / 255.0,
                f64::from(b) / 255.0,
                1.0,
            );
            fill.setFill();
            path.fill();
            if let Some((r, g, b)) = mark.style.border {
                path.setLineWidth(mark.style.size.fraction() * edge * RING);
                NSColor::colorWithSRGBRed_green_blue_alpha(
                    f64::from(r) / 255.0,
                    f64::from(g) / 255.0,
                    f64::from(b) / 255.0,
                    1.0,
                )
                .setStroke();
                path.stroke();
            }
            if let Some(label) = mark.label() {
                draw_label(&label, box_);
            }
        }
        objc2::runtime::Bool::YES
    });
    Some(NSImage::imageWithSize_flipped_drawingHandler(size, false, &handler))
}

/// Draws a count's digits centered in its mark, in white.
fn draw_label(label: &str, box_: objc2_foundation::NSRect) {
    use objc2_app_kit::{
        NSColor, NSFont, NSFontAttributeName, NSForegroundColorAttributeName,
        NSMutableParagraphStyle, NSParagraphStyleAttributeName, NSStringDrawing,
        NSTextAlignment,
    };
    use objc2_foundation::{NSDictionary, NSPoint, NSRect, NSSize, NSString};

    let size = box_.size.height * TEXT;
    let font = NSFont::boldSystemFontOfSize(size);
    let paragraph = NSMutableParagraphStyle::new();
    paragraph.setAlignment(NSTextAlignment::Center);
    let attributes = NSDictionary::from_slices(
        &[
            unsafe { NSFontAttributeName },
            unsafe { NSForegroundColorAttributeName },
            unsafe { NSParagraphStyleAttributeName },
        ],
        &[
            &*font as &objc2::runtime::AnyObject,
            &*NSColor::whiteColor(),
            &*paragraph,
        ],
    );
    // Cap height is what centers digits by eye, so the box is nudged down
    // from a plain vertical center.
    let text = NSString::from_str(label);
    let height = size * 1.2;
    let origin = NSPoint::new(
        box_.origin.x,
        box_.origin.y + (box_.size.height - height) / 2.0 + size * 0.06,
    );
    unsafe {
        text.drawInRect_withAttributes(
            NSRect::new(origin, NSSize::new(box_.size.width, height)),
            Some(&attributes),
        )
    };
}

/// The artwork, decoded once. It is most of a megabyte of PNG and it never
/// changes; every badge draws its marks over the same image.
fn base_image() -> Option<objc2::rc::Retained<objc2_app_kit::NSImage>> {
    use objc2::AnyThread;
    use objc2_app_kit::NSImage;
    use objc2_foundation::NSData;
    use std::cell::RefCell;

    thread_local! {
        static BASE: RefCell<Option<objc2::rc::Retained<NSImage>>> =
            const { RefCell::new(None) };
    }
    BASE.with(|base| {
        let mut base = base.borrow_mut();
        if base.is_none() {
            let data = unsafe {
                NSData::dataWithBytes_length(
                    APP_ICON_PNG.as_ptr().cast(),
                    APP_ICON_PNG.len(),
                )
            };
            *base = NSImage::initWithData(NSImage::alloc(), &data);
        }
        base.clone()
    })
}

/// Where each mark goes: centered on the artwork's rounded corner so it
/// straddles the edge the way a system badge does, further marks in that
/// corner stepping inward along it. A count is a pill, wide enough for its
/// digits. Coordinates are AppKit's — origin bottom-left.
fn mark_rects(
    marks: &[crate::rules::badge::Mark],
    width: f64,
    height: f64,
) -> Vec<(objc2_foundation::NSRect, crate::rules::badge::Mark)> {
    use crate::rules::badge::{Corner, MarkSize};
    use objc2_foundation::{NSPoint, NSRect, NSSize};

    let edge = width.min(height);
    // Marks are anchored to the image's own corners, where the system badge
    // sits, not to the artwork's rounded square inside it. Half the ring is
    // kept clear, whether or not this mark draws one, so a bordered mark is
    // not shaved off by the image bounds and marks of both kinds line up.
    let ring = MarkSize::Large.fraction() * edge * RING / 2.0;
    let (left, right) = (ring, width - ring);
    let (bottom, top) = (ring, height - ring);
    let gap = GAP * edge;

    let mut out = Vec::with_capacity(marks.len());
    for corner in [Corner::TopLeft, Corner::TopRight, Corner::BottomLeft, Corner::BottomRight]
    {
        // The mark in the corner sets the row's center line; the rest follow
        // it inward along the (straight) horizontal edge.
        let mut previous: Option<(f64, f64, f64)> = None;
        for mark in marks.iter().filter(|mark| mark.style.corner == corner) {
            let h = mark.style.size.fraction() * edge;
            let w = mark_width(&mark.label(), h);
            let (x, cy) = match previous {
                None => {
                    let x = match corner {
                        Corner::TopLeft | Corner::BottomLeft => left,
                        Corner::TopRight | Corner::BottomRight => right - w,
                    };
                    let cy = match corner {
                        Corner::TopLeft | Corner::TopRight => top - h / 2.0,
                        Corner::BottomLeft | Corner::BottomRight => bottom + h / 2.0,
                    };
                    (x, cy)
                }
                // Whatever their sizes, a row shares one center line.
                Some((last_x, last_w, row_cy)) => {
                    let x = match corner {
                        Corner::TopLeft | Corner::BottomLeft => last_x + last_w + gap,
                        Corner::TopRight | Corner::BottomRight => last_x - gap - w,
                    };
                    (x, row_cy)
                }
            };
            previous = Some((x, w, cy));
            out.push((
                NSRect::new(NSPoint::new(x, cy - h / 2.0), NSSize::new(w, h)),
                *mark,
            ));
        }
    }
    out
}

/// A mark's width: a circle for a dot, a pill wide enough for a count's
/// digits.
fn mark_width(label: &Option<String>, height: f64) -> f64 {
    match label {
        None => height,
        // Digits at `TEXT` of the height, plus a cap's worth of padding.
        Some(label) => height.max(label.chars().count() as f64 * height * TEXT * 0.62 + height * 0.5),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::badge::{Corner, Mark, MarkSize, MarkStyle};

    fn dot(corner: Corner, size: MarkSize) -> Mark {
        Mark { style: MarkStyle { corner, size, ..MarkStyle::default() }, count: None }
    }

    #[test]
    fn each_corner_anchors_its_own_mark() {
        let marks = [
            dot(Corner::TopRight, MarkSize::Medium),
            dot(Corner::BottomLeft, MarkSize::Medium),
        ];
        let rects = mark_rects(&marks, 1000.0, 1000.0);
        let (top_right, bottom_left) = (rects[0].0, rects[1].0);
        assert!(top_right.origin.x > 500.0 && top_right.origin.y > 500.0, "{top_right:?}");
        assert!(bottom_left.origin.x < 500.0 && bottom_left.origin.y < 500.0);
    }

    #[test]
    fn a_mark_sits_in_the_image_corner_without_being_clipped() {
        for size in [MarkSize::Small, MarkSize::Medium, MarkSize::Large] {
            let rects = mark_rects(&[dot(Corner::TopRight, size)], 1000.0, 1000.0);
            let rect = rects[0].0;
            // Flush to the corner: past the artwork's rounded square, into
            // the margin the system badge would use.
            let art_edge = 1000.0 * (1.0 - ART_INSET);
            assert!(
                rect.origin.x + rect.size.width > art_edge
                    && rect.origin.y + rect.size.height > art_edge,
                "{size:?} does not reach the corner: {rect:?}",
            );
            // The ring is drawn centered on the path, so leave it room too.
            let ring = size.fraction() * 1000.0 * RING / 2.0;
            assert!(rect.origin.x + rect.size.width + ring <= 1000.0, "clipped: {rect:?}");
            assert!(rect.origin.y + rect.size.height + ring <= 1000.0, "clipped: {rect:?}");
        }
    }

    #[test]
    fn a_count_is_a_pill_that_grows_with_its_digits() {
        let count = |n| Mark { style: MarkStyle::default(), count: Some(n) };
        let rects = mark_rects(&[count(7)], 1000.0, 1000.0);
        let single = rects[0].0;
        assert_eq!(single.size.width, single.size.height, "one digit stays a circle");
        let rects = mark_rects(&[count(128)], 1000.0, 1000.0);
        assert!(rects[0].0.size.width > single.size.width, "three digits are wider");
        assert_eq!(rects[0].0.size.height, single.size.height, "same height");
    }

    #[test]
    fn marks_in_one_corner_line_up_inward_without_overlapping() {
        let marks = [
            dot(Corner::TopRight, MarkSize::Medium),
            dot(Corner::TopRight, MarkSize::Small),
        ];
        let rects = mark_rects(&marks, 1000.0, 1000.0);
        let (first, second) = (rects[0].0, rects[1].0);
        assert!(second.origin.x + second.size.width <= first.origin.x, "growing inward");
        assert_eq!(
            first.origin.y + first.size.height / 2.0,
            second.origin.y + second.size.height / 2.0,
            "a row shares one center line",
        );
    }
}

/// Renders the badged icon to files so the marks can be looked at — sizes
/// and placement are a visual judgement the geometry tests cannot make.
/// Not part of the suite:
/// `cargo test --lib -- --ignored preview --nocapture`.
#[cfg(test)]
mod preview {
    use super::*;
    use crate::rules::badge::{Corner, Mark, MarkSize, MarkStyle};

    fn mark(color: crate::color::Rgb, corner: Corner, count: Option<u64>) -> Mark {
        Mark {
            style: MarkStyle {
                color,
                corner,
                size: MarkSize::default(),
                border: None,
            },
            count,
        }
    }

    fn bordered(mark: Mark, color: crate::color::Rgb) -> Mark {
        Mark { style: MarkStyle { border: Some(color), ..mark.style }, ..mark }
    }

    #[test]
    #[ignore]
    fn write_preview() {
        let red = MarkStyle::default().color;
        let cases: Vec<(&str, Vec<Mark>)> = vec![
            ("dot", vec![mark(red, Corner::TopRight, None)]),
            ("count", vec![mark(red, Corner::TopRight, Some(12))]),
            ("count-big", vec![mark(red, Corner::TopRight, Some(348))]),
            (
                "bordered",
                vec![
                    bordered(mark(red, Corner::TopRight, None), (0xd1, 0x9a, 0x66)),
                    bordered(mark(red, Corner::BottomLeft, Some(12)), (0xff, 0xff, 0xff)),
                ],
            ),
            (
                "mixed",
                vec![
                    mark(red, Corner::TopRight, Some(4)),
                    mark((0x61, 0xaf, 0xef), Corner::TopRight, None),
                    mark((0x98, 0xc3, 0x79), Corner::BottomLeft, Some(21)),
                ],
            ),
            ("plain", vec![]),
        ];
        for (name, marks) in cases {
            let image = badged_image(&marks).expect("image");
            let tiff = image.TIFFRepresentation().expect("tiff");
            let path = std::env::temp_dir().join(format!("dot-preview-{name}.tiff"));
            std::fs::write(&path, tiff.to_vec()).expect("write");
            println!("{}", path.display());
        }
    }
}
