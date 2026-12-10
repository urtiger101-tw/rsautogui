//! Set-of-Mark for `capture {marks:true}`: picks the actionable UI
//! Automation elements inside the captured region, maps them to image
//! pixels and draws numbered boxes on the returned image only. Pure logic;
//! the server calls no model.
use autogui::{Rect, Screenshot, UiNode};
use std::collections::HashSet;

/// Most marks one capture carries.
pub(super) const MAX_MARKS: usize = 255;
/// Smallest element side, in desktop pixels, that gets a mark.
const MIN_SIDE: i32 = 8;
/// Longest element name reported, in characters.
const NAME_CHARS: usize = 80;

/// Patterns that make an element worth marking.
const PATTERNS: [&str; 5] = ["invoke", "toggle", "select", "expand_collapse", "value"];
/// Roles marked even when the provider reports no pattern.
const ROLES: [&str; 14] = [
    "Button",
    "CheckBox",
    "ComboBox",
    "Edit",
    "Hyperlink",
    "ListItem",
    "MenuItem",
    "RadioButton",
    "Slider",
    "Spinner",
    "SplitButton",
    "TabItem",
    "TreeItem",
    "DataItem",
];

/// One numbered element of a capture.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Mark {
    /// 1-based number drawn on the image.
    pub mark: u32,
    /// Walk index of the element in its snapshot (for the element ref).
    pub index: usize,
    pub role: String,
    /// At most 80 characters; untrusted app data.
    pub name: String,
    /// Element rectangle clipped to the captured region, desktop pixels.
    pub rect: Rect,
    /// Box in image pixels: left, top, right, bottom (exclusive).
    pub bounds: (u32, u32, u32, u32),
    /// Image-relative centre, valid for `click_at`.
    pub x: i32,
    pub y: i32,
}

fn actionable(node: &UiNode) -> bool {
    node.patterns.iter().any(|p| PATTERNS.contains(&p.as_str()))
        || ROLES.iter().any(|r| r.eq_ignore_ascii_case(&node.role))
}

fn clip(rect: Rect, region: Rect) -> Option<Rect> {
    let left = rect.left.max(region.left);
    let top = rect.top.max(region.top);
    let right = rect.right().min(region.right());
    let bottom = rect.bottom().min(region.bottom());
    (right > left && bottom > top).then(|| Rect::new(left, top, right - left, bottom - top))
}

/// Region-relative desktop offset to image pixels (floor), kept inside the image.
fn to_image(offset: i64, image: u32, desktop: i32) -> u32 {
    let v = offset * i64::from(image) / i64::from(desktop.max(1));
    u32::try_from(v.clamp(0, i64::from(image.saturating_sub(1)))).unwrap_or(0)
}

/// Chooses the marks for `nodes` captured as `region` and returned as an
/// `image`-sized picture; the flag is true when more than 255 qualified.
pub(super) fn select(nodes: &[UiNode], region: Rect, image: (u32, u32)) -> (Vec<Mark>, bool) {
    let (iw, ih) = image;
    if region.width <= 0 || region.height <= 0 || iw == 0 || ih == 0 {
        return (Vec::new(), false);
    }
    let scale_x = f64::from(iw) / f64::from(region.width);
    let scale_y = f64::from(ih) / f64::from(region.height);
    // The box must also cover at least two image pixels per side.
    let min_w = MIN_SIDE.max((2.0 / scale_x).ceil() as i32);
    let min_h = MIN_SIDE.max((2.0 / scale_y).ceil() as i32);
    let mut seen = HashSet::new();
    let mut found = Vec::new();
    for node in nodes {
        if !node.enabled || node.offscreen || !actionable(node) {
            continue;
        }
        let Some(rect) = clip(node.rect, region) else {
            continue;
        };
        if rect.width < min_w || rect.height < min_h {
            continue;
        }
        if seen.insert((rect.left, rect.top, rect.width, rect.height)) {
            found.push((node, rect));
        }
    }
    found.sort_by_key(|(_, r)| (r.top, r.left));
    let truncated = found.len() > MAX_MARKS;
    found.truncate(MAX_MARKS);
    let marks = found
        .into_iter()
        .zip(1u32..)
        .map(|((node, rect), mark)| {
            let rx = i64::from(rect.left - region.left);
            let ry = i64::from(rect.top - region.top);
            let x0 = to_image(rx, iw, region.width);
            let y0 = to_image(ry, ih, region.height);
            let x1 = to_image(rx + i64::from(rect.width) - 1, iw, region.width) + 1;
            let y1 = to_image(ry + i64::from(rect.height) - 1, ih, region.height) + 1;
            let cx = to_image(rx + i64::from(rect.width) / 2, iw, region.width);
            let cy = to_image(ry + i64::from(rect.height) / 2, ih, region.height);
            Mark {
                mark,
                index: node.index,
                role: node.role.clone(),
                name: node.name.chars().take(NAME_CHARS).collect(),
                rect,
                bounds: (x0, y0, x1, y1),
                x: i32::try_from(cx).unwrap_or(0),
                y: i32::try_from(cy).unwrap_or(0),
            }
        })
        .collect();
    (marks, truncated)
}

/// 5x7 digit glyphs, one row per entry, bit 4 = leftmost column.
const GLYPHS: [[u8; 7]; 10] = [
    [0x0e, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0e],
    [0x04, 0x0c, 0x04, 0x04, 0x04, 0x04, 0x0e],
    [0x0e, 0x11, 0x01, 0x02, 0x04, 0x08, 0x1f],
    [0x1f, 0x02, 0x04, 0x02, 0x01, 0x11, 0x0e],
    [0x02, 0x06, 0x0a, 0x12, 0x1f, 0x02, 0x02],
    [0x1f, 0x10, 0x1e, 0x01, 0x01, 0x11, 0x0e],
    [0x06, 0x08, 0x10, 0x1e, 0x11, 0x11, 0x0e],
    [0x1f, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
    [0x0e, 0x11, 0x11, 0x0e, 0x11, 0x11, 0x0e],
    [0x0e, 0x11, 0x11, 0x0f, 0x01, 0x02, 0x0c],
];
const PALETTE: [[u8; 3]; 6] = [
    [230, 25, 75],
    [0, 130, 200],
    [60, 180, 75],
    [245, 130, 48],
    [145, 30, 180],
    [0, 128, 128],
];

/// Size in pixels of the label for `mark` at glyph scale `s`.
fn label_size(mark: u32, s: u32) -> (u32, u32) {
    let digits = mark.to_string().len() as u32;
    (digits * 6 * s - s + 4 * s, 7 * s + 4 * s)
}

/// Top-left of a label of size `label` for a box: outside above-left when it
/// fits, else inside the top-left corner; always clamped into the image.
pub(super) fn label_origin(
    bounds: (u32, u32, u32, u32),
    label: (u32, u32),
    image: (u32, u32),
) -> (u32, u32) {
    let (x0, y0, ..) = bounds;
    let y = if y0 >= label.1 { y0 - label.1 } else { y0 };
    let max_x = image.0.saturating_sub(label.0);
    let max_y = image.1.saturating_sub(label.1);
    (x0.min(max_x), y.min(max_y))
}

fn put(image: &mut Screenshot, x: u32, y: u32, rgb: [u8; 3]) {
    if x < image.width && y < image.height {
        let at = (y as usize * image.width as usize + x as usize) * 3;
        if let Some(px) = image.pixels.get_mut(at..at + 3) {
            px.copy_from_slice(&rgb);
        }
    }
}

fn fill(image: &mut Screenshot, x: u32, y: u32, w: u32, h: u32, rgb: [u8; 3]) {
    for yy in y..y.saturating_add(h).min(image.height) {
        for xx in x..x.saturating_add(w).min(image.width) {
            put(image, xx, yy, rgb);
        }
    }
}

/// Draws a border and a numbered label for every mark. Only the image passed
/// in changes; the capture proof keeps its clean frame.
pub(super) fn annotate(image: &mut Screenshot, marks: &[Mark]) {
    let s = (image.width / 640).clamp(1, 3);
    for m in marks {
        let color = PALETTE[(m.mark as usize - 1) % PALETTE.len()];
        let (x0, y0, x1, y1) = m.bounds;
        let (w, h) = (x1.saturating_sub(x0), y1.saturating_sub(y0));
        let t = s.min(w / 2).min(h / 2).max(1);
        fill(image, x0, y0, w, t, color);
        fill(image, x0, y1.saturating_sub(t), w, t, color);
        fill(image, x0, y0, t, h, color);
        fill(image, x1.saturating_sub(t), y0, t, h, color);
        let label = label_size(m.mark, s);
        let (lx, ly) = label_origin(m.bounds, label, (image.width, image.height));
        fill(image, lx, ly, label.0, label.1, color);
        let luma =
            299 * u32::from(color[0]) + 587 * u32::from(color[1]) + 114 * u32::from(color[2]);
        let ink = if luma > 150_000 {
            [0, 0, 0]
        } else {
            [255, 255, 255]
        };
        for (i, digit) in m.mark.to_string().bytes().enumerate() {
            let glyph = GLYPHS[usize::from(digit - b'0')];
            let gx = lx + 2 * s + i as u32 * 6 * s;
            for (row, bits) in glyph.iter().enumerate() {
                for col in 0..5u32 {
                    if bits >> (4 - col) & 1 == 1 {
                        fill(image, gx + col * s, ly + 2 * s + row as u32 * s, s, s, ink);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(index: usize, role: &str, rect: Rect, patterns: &[&str]) -> UiNode {
        UiNode {
            index,
            depth: 1,
            role: role.into(),
            name: format!("n{index}"),
            automation_id: String::new(),
            rect,
            enabled: true,
            focused: false,
            offscreen: false,
            patterns: patterns.iter().map(|p| (*p).into()).collect(),
            value: None,
            runtime_id: Vec::new(),
        }
    }
    const REGION: Rect = Rect {
        left: 100,
        top: 50,
        width: 400,
        height: 300,
    };
    fn pick(nodes: &[UiNode]) -> (Vec<Mark>, bool) {
        select(nodes, REGION, (400, 300))
    }
    fn blank(w: u32, h: u32) -> Screenshot {
        Screenshot::new(w, h, vec![128; (w * h * 3) as usize]).unwrap()
    }

    #[test]
    fn filter_rules() {
        let r = Rect::new(120, 70, 50, 20);
        let mut off = node(1, "Button", r, &["invoke"]);
        off.offscreen = true;
        let mut disabled = node(2, "Button", r, &["invoke"]);
        disabled.enabled = false;
        let text = node(3, "Text", r, &["focus"]);
        let pane = node(4, "Pane", r, &[]);
        let outside = node(5, "Button", Rect::new(900, 900, 50, 20), &["invoke"]);
        let tiny = node(6, "Button", Rect::new(120, 70, 7, 20), &["invoke"]);
        let by_role = node(7, "Hyperlink", Rect::new(120, 100, 50, 20), &[]);
        let by_pattern = node(8, "Custom", Rect::new(120, 130, 50, 20), &["value"]);
        let (marks, truncated) = pick(&[
            off, disabled, text, pane, outside, tiny, by_role, by_pattern,
        ]);
        assert!(!truncated);
        let got: Vec<usize> = marks.iter().map(|m| m.index).collect();
        assert_eq!(got, vec![7, 8]);
        assert_eq!(marks[0].mark, 1);
        assert_eq!(marks[1].mark, 2);
    }

    #[test]
    fn dedupes_orders_and_clips() {
        let a = node(1, "Button", Rect::new(300, 200, 50, 20), &["invoke"]);
        let dup = node(2, "Button", Rect::new(300, 200, 50, 20), &["invoke"]);
        let b = node(3, "Button", Rect::new(200, 100, 50, 20), &["invoke"]);
        let c = node(4, "Button", Rect::new(150, 100, 20, 20), &["invoke"]);
        let edge = node(5, "Button", Rect::new(480, 330, 100, 100), &["invoke"]);
        let (marks, _) = pick(&[a, dup, b, c, edge]);
        let got: Vec<usize> = marks.iter().map(|m| m.index).collect();
        assert_eq!(got, vec![4, 3, 1, 5]);
        assert_eq!(marks[3].rect, Rect::new(480, 330, 20, 20));
        assert_eq!(marks[3].bounds, (380, 280, 400, 300));
    }

    #[test]
    fn caps_at_255_and_reports_truncation() {
        let nodes: Vec<UiNode> = (0..300)
            .map(|i| {
                node(
                    i,
                    "Button",
                    Rect::new(
                        100 + (i as i32 % 20) * 20,
                        50 + (i as i32 / 20) * 18,
                        18,
                        16,
                    ),
                    &["invoke"],
                )
            })
            .collect();
        let (marks, truncated) = pick(&nodes);
        assert_eq!(marks.len(), 255);
        assert!(truncated);
        assert_eq!(marks[254].mark, 255);
        let (marks, truncated) = pick(&nodes[..255]);
        assert_eq!(marks.len(), 255);
        assert!(!truncated);
    }

    #[test]
    fn name_is_clipped() {
        let mut n = node(1, "Button", Rect::new(120, 70, 50, 20), &["invoke"]);
        n.name = "x".repeat(200);
        assert_eq!(pick(&[n]).0[0].name.chars().count(), 80);
    }

    #[test]
    fn centres_round_trip_at_every_scale() {
        for (iw, ih) in [(400, 300), (200, 150), (40, 30)] {
            let n = node(1, "Button", Rect::new(237, 113, 61, 47), &["invoke"]);
            let (marks, _) = select(&[n], REGION, (iw, ih));
            assert_eq!(marks.len(), 1, "scale {iw}");
            let m = &marks[0];
            let (w, h) = (REGION.width, REGION.height);
            let dx = REGION.left + super::super::input::scale_axis(m.x, iw as i32, w);
            let dy = REGION.top + super::super::input::scale_axis(m.y, ih as i32, h);
            assert!(
                m.rect.contains(dx, dy),
                "scale {iw}: {dx},{dy} outside {:?}",
                m.rect
            );
        }
    }

    #[test]
    fn small_elements_vanish_when_downscaled() {
        // 12 px wide is fine at 1.0 but under two image pixels at 0.1.
        let n = node(1, "Button", Rect::new(120, 70, 12, 12), &["invoke"]);
        assert_eq!(
            select(std::slice::from_ref(&n), REGION, (400, 300)).0.len(),
            1
        );
        assert!(select(&[n], REGION, (40, 30)).0.is_empty());
    }

    #[test]
    fn label_origin_edges() {
        let image = (100, 80);
        assert_eq!(label_origin((20, 30, 60, 60), (10, 12), image), (20, 18));
        assert_eq!(label_origin((20, 5, 60, 60), (10, 12), image), (20, 5));
        assert_eq!(label_origin((95, 30, 100, 60), (10, 12), image), (90, 18));
        assert_eq!(label_origin((0, 0, 5, 5), (10, 12), image), (0, 0));
    }

    fn px(img: &Screenshot, x: u32, y: u32) -> [u8; 3] {
        let at = ((y * img.width + x) * 3) as usize;
        [img.pixels[at], img.pixels[at + 1], img.pixels[at + 2]]
    }
    fn mark_at(n: u32, bounds: (u32, u32, u32, u32)) -> Mark {
        Mark {
            mark: n,
            index: 0,
            role: "Button".into(),
            name: String::new(),
            rect: Rect::new(0, 0, 1, 1),
            bounds,
            x: 0,
            y: 0,
        }
    }

    #[test]
    fn annotate_draws_border_and_leaves_far_pixels() {
        let mut img = blank(200, 120);
        annotate(&mut img, &[mark_at(1, (40, 40, 120, 90))]);
        assert_eq!(px(&img, 40, 60), PALETTE[0]);
        assert_eq!(px(&img, 119, 60), PALETTE[0]);
        assert_eq!(px(&img, 80, 40), PALETTE[0]);
        assert_eq!(px(&img, 80, 89), PALETTE[0]);
        assert_eq!(px(&img, 80, 65), [128; 3]);
        assert_eq!(px(&img, 5, 5), [128; 3]);
        assert_eq!(px(&img, 190, 110), [128; 3]);
    }

    #[test]
    fn annotate_survives_edge_boxes_and_tells_digits_apart() {
        let mut img = blank(64, 48);
        annotate(
            &mut img,
            &[
                mark_at(7, (0, 0, 64, 48)),
                mark_at(255, (60, 44, 64, 48)),
                mark_at(3, (0, 0, 1, 1)),
            ],
        );
        let (mut a, mut b) = (blank(100, 60), blank(100, 60));
        annotate(&mut a, &[mark_at(1, (10, 30, 50, 55))]);
        annotate(&mut b, &[mark_at(10, (10, 30, 50, 55))]);
        assert_ne!(a.pixels, b.pixels);
    }
}
