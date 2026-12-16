//! `capture` and `display_capture`: lossless PNG (or opt-in JPEG) results,
//! `max_width` scaling, Set-of-Mark overlays and the single-use capture
//! proof for pointer tools.
use super::input::CaptureProof;
use super::marks;
use super::session::{Session, decode, rect};
use super::ui;
use crate::cli::{active, capture_region};
use crate::cover::{Target as _, read_uncovered, visible_geometry};
use autogui::{Error, Rect, Result, Screenshot};
use base64::Engine;
use serde::Deserialize;
use serde_json::{Value, json};
use std::borrow::Cow;
use std::time::Instant;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Target {
    target: String,
    display: Option<String>,
    max_width: Option<u32>,
    format: Option<String>,
    quality: Option<u32>,
    marks: Option<bool>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CaptureRect {
    left: i32,
    top: i32,
    width: i32,
    height: i32,
}
impl From<CaptureRect> for Rect {
    fn from(r: CaptureRect) -> Self {
        Self::new(r.left, r.top, r.width, r.height)
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DisplayCapture {
    display: String,
    region: Option<CaptureRect>,
    max_width: Option<u32>,
    format: Option<String>,
    quality: Option<u32>,
}

/// Lossless PNG for MCP captures: zlib level 1 with the Sub filter. On a
/// synthetic 1920x1080 desktop this is ~3.7x faster and ~43% smaller than
/// `write_to` (image 0.25 defaults: fdeflate "fast" + adaptive filtering,
/// whose per-row filter search dominates); see `png_encode_bench`.
fn encode_png(
    width: u32,
    height: u32,
    pixels: &[u8],
    compression: image::codecs::png::CompressionType,
    filter: image::codecs::png::FilterType,
) -> Result<Vec<u8>> {
    use image::ImageEncoder;
    let mut bytes = Vec::new();
    image::codecs::png::PngEncoder::new_with_quality(&mut bytes, compression, filter)
        .write_image(pixels, width, height, image::ExtendedColorType::Rgb8)
        .map_err(|e| Error::Screenshot(e.to_string()))?;
    Ok(bytes)
}
/// How a capture is encoded for the agent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Encoding {
    Png,
    Jpeg(u8),
}

impl Encoding {
    /// Parses `format` (png|jpeg, default png) and `quality` (1..=100,
    /// default 75, jpeg only).
    fn parse(format: Option<&str>, quality: Option<u32>) -> Result<Self> {
        match format.unwrap_or("png") {
            "png" if quality.is_none() => Ok(Self::Png),
            "png" => Err(Error::InvalidArgument("quality requires format jpeg")),
            "jpeg" => match quality.unwrap_or(75) {
                q @ 1..=100 => Ok(Self::Jpeg(q as u8)),
                _ => Err(Error::InvalidArgument("quality must be 1..100")),
            },
            _ => Err(Error::InvalidArgument("format must be png|jpeg")),
        }
    }
    fn name(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg(_) => "jpeg",
        }
    }
    fn mime(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg(_) => "image/jpeg",
        }
    }
}

fn encode_jpeg(width: u32, height: u32, pixels: &[u8], quality: u8) -> Result<Vec<u8>> {
    use image::ImageEncoder;
    let mut bytes = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, quality)
        .write_image(pixels, width, height, image::ExtendedColorType::Rgb8)
        .map_err(|e| Error::Screenshot(e.to_string()))?;
    Ok(bytes)
}

fn image_result(frame: &Screenshot, mut metadata: Value, encoding: Encoding) -> Result<Value> {
    let expected = u64::from(frame.width) * u64::from(frame.height) * 3;
    if frame.width == 0 || frame.height == 0 || frame.pixels.len() as u64 != expected {
        return Err(Error::InvalidArgument("invalid frame"));
    }
    let bytes = match encoding {
        Encoding::Png => encode_png(
            frame.width,
            frame.height,
            &frame.pixels,
            image::codecs::png::CompressionType::Level(1),
            image::codecs::png::FilterType::Sub,
        )?,
        Encoding::Jpeg(quality) => encode_jpeg(frame.width, frame.height, &frame.pixels, quality)?,
    };
    if bytes.len() > 12 * 1024 * 1024 {
        return Err(Error::InvalidArgument(
            "image exceeds 12 MiB; request a smaller region or lower quality",
        ));
    }
    metadata["format"] = json!(encoding.name());
    // Image tools keep the image block; the metadata is also structured.
    Ok(
        json!({"content":[{"type":"text","text":metadata.to_string()},
        {"type":"image","mimeType":encoding.mime(),"data":base64::engine::general_purpose::STANDARD.encode(bytes)}],
        "structuredContent":metadata,"isError":false}),
    )
}
/// Accepted `max_width` range for `capture` and `display_capture`.
const MAX_WIDTH_RANGE: std::ops::RangeInclusive<u32> = 256..=16_384;

/// Rejects an out-of-range `max_width` before a capture has any effect.
fn check_max_width(max_width: Option<u32>) -> Result<()> {
    match max_width {
        Some(w) if !MAX_WIDTH_RANGE.contains(&w) => {
            Err(Error::InvalidArgument("max_width must be 256..16384"))
        }
        _ => Ok(()),
    }
}
fn to_i32(v: u32) -> Result<i32> {
    i32::try_from(v).map_err(|_| Error::InvalidArgument("image dimensions overflow"))
}
/// The image returned to the agent: `frame` itself, or a copy at most
/// `max_width` wide with the aspect ratio kept. The proof keeps the
/// full-resolution frame for its pixel checks.
fn image_size(frame: &Screenshot, max_width: Option<u32>) -> Result<(u32, u32)> {
    check_max_width(max_width)?;
    let Some(max_width) = max_width.filter(|&w| frame.width > w) else {
        return Ok((frame.width, frame.height));
    };
    let height = (u64::from(frame.height) * u64::from(max_width) + u64::from(frame.width) / 2)
        / u64::from(frame.width);
    let height = u32::try_from(height.max(1))
        .map_err(|_| Error::InvalidArgument("image dimensions overflow"))?;
    Ok((max_width, height))
}

/// Only marked or resized images need their own pixels. Keep the original
/// frame untouched for the single-use proof.
fn agent_image(frame: &Screenshot, (width, height): (u32, u32)) -> Result<Cow<'_, Screenshot>> {
    if (width, height) == (frame.width, frame.height) {
        return Ok(Cow::Borrowed(frame));
    }
    let source = image::ImageBuffer::<image::Rgb<u8>, &[u8]>::from_raw(
        frame.width,
        frame.height,
        frame.pixels.as_slice(),
    )
    .ok_or(Error::InvalidArgument("invalid frame"))?;
    let scaled = image::imageops::thumbnail(&source, width, height);
    Screenshot::new(width, height, scaled.into_raw()).map(Cow::Owned)
}
/// Image size and scale metadata shared by both capture tools.
fn image_metadata(metadata: &mut Value, (width, height): (u32, u32), region: Rect) {
    metadata["image"] = json!({"width":width,"height":height});
    metadata["scale"] = json!(f64::from(width) / f64::from(region.width.max(1)));
}

fn finish(
    frame: &Screenshot,
    size: (u32, u32),
    mut metadata: Value,
    encoding: Encoding,
    include_image: bool,
    marks: &[marks::Mark],
) -> Result<Value> {
    if !include_image {
        // No image block goes on the wire. Avoid resizing, drawing, encoding
        // and base64, but preserve the coordinate system and proof.
        metadata["format"] = json!(encoding.name());
        return Ok(super::session::text(metadata));
    }
    let mut image = agent_image(frame, size)?;
    if !marks.is_empty() {
        marks::annotate(image.to_mut(), marks);
    }
    image_result(&image, metadata, encoding)
}

/// Runs `capture` or `display_capture`.
pub(super) fn call(
    session: &mut Session,
    name: &str,
    args: Value,
    check: &dyn Fn() -> Result<()>,
    include_image: bool,
) -> Result<Value> {
    match name {
        "capture" => capture(session, args, check, include_image),
        "display_capture" => display_capture(session, args, check, include_image),
        _ => Err(Error::InvalidArgument("unknown tool")),
    }
}

fn display_capture(
    session: &mut Session,
    args: Value,
    check: &dyn Fn() -> Result<()>,
    include_image: bool,
) -> Result<Value> {
    let a: DisplayCapture = decode(args)?;
    let display = session.display(&a.display)?;
    let region = a.region.map(Rect::from).unwrap_or(display.bounds());
    if region.width <= 0
        || region.height <= 0
        || i64::from(region.width) * i64::from(region.height) > 16_777_216
    {
        return Err(Error::InvalidArgument(
            "capture region must be positive and at most 16 megapixels",
        ));
    }
    check_max_width(a.max_width)?;
    let encoding = Encoding::parse(a.format.as_deref(), a.quality)?;
    check()?;
    let frame = capture_region(session.gui()?, Some(&display), region)?;
    check()?;
    let dimensions = image_size(&frame, a.max_width)?;
    let id = session.next_capture_id()?;
    let taken = Instant::now();
    let mut metadata = json!({"display":a.display,"device_name":display.name(),"region":rect(region),"coordinates":"windows desktop physical pixels","capture_id":id,"pointer_coordinates":"image-relative pixels of the returned image; origin at its top-left; use with display (not target)","expires_in_seconds":60,"single_use":true});
    image_metadata(&mut metadata, dimensions, region);
    let size = (to_i32(dimensions.0)?, to_i32(dimensions.1)?);
    let output = finish(&frame, dimensions, metadata, encoding, include_image, &[])?;
    // Screen-level proof: no window, bounds are the captured region.
    session.capture = Some(CaptureProof {
        id,
        target: None,
        display: Some(a.display),
        bounds: region,
        region,
        frame,
        image: size,
        taken,
    });
    Ok(output)
}

fn capture(
    session: &mut Session,
    args: Value,
    check: &dyn Fn() -> Result<()>,
    include_image: bool,
) -> Result<Value> {
    let a: Target = decode(args)?;
    check_max_width(a.max_width)?;
    let encoding = Encoding::parse(a.format.as_deref(), a.quality)?;
    let marked = a.marks.unwrap_or(false);
    let display = a
        .display
        .as_deref()
        .map(|key| session.display(key))
        .transpose()?;
    let window = session.target(&a.target)?;
    check()?;
    window.activate()?;
    active(&window)?;
    // The visible frame only: GetWindowRect's invisible borders would add a
    // strip of the windows behind.
    let (bounds, region) = visible_geometry(session.gui()?, &window, display.as_ref())?;
    check()?;
    if i64::from(region.width) * i64::from(region.height) > 16_777_216 {
        return Err(Error::InvalidArgument(
            "capture exceeds 16 megapixels; resize window",
        ));
    }
    // Privacy: never return another window's pixels as the target's. A
    // window in front (another app, a remote session) refuses the capture,
    // checked before and again after the pixels are read.
    let frame = read_uncovered(session.gui()?, &window, display.as_ref(), region)?;
    let snapshot = if marked {
        check()?;
        Some(ui::snapshot_for_marks(session, &window, check)?)
    } else {
        None
    };
    if bounds != window.visible_bounds()? {
        return Err(Error::InvalidArgument("window moved during capture; retry"));
    }
    check()?;
    let dimensions = image_size(&frame, a.max_width)?;
    let id = session.next_capture_id()?;
    let taken = Instant::now();
    let mut metadata = json!({"target":a.target,"display":a.display,"region":rect(region),"coordinates":"windows desktop physical pixels","capture_id":id,"pointer_coordinates":"image-relative pixels of the returned image; origin at its top-left","expires_in_seconds":60,"single_use":true});
    image_metadata(&mut metadata, dimensions, region);
    let size = (to_i32(dimensions.0)?, to_i32(dimensions.1)?);
    let marks = if let Some(snapshot) = snapshot {
        // Like ui_snapshot, a marked capture starts a new ref generation.
        let generation = ui::issue_refs(session, &a.target, &snapshot)?;
        let (picked, truncated) = marks::select(&snapshot.nodes, region, dimensions);
        metadata["marks"] = Value::Array(
            picked
                .iter()
                .map(|m| {
                    json!({"mark":m.mark,"element":ui::ref_text(generation, m.index),"role":m.role,"name":m.name,"x":m.x,"y":m.y,"rect":rect(m.rect)})
                })
                .collect(),
        );
        metadata["marks_truncated"] = json!(truncated);
        picked
    } else {
        Vec::new()
    };
    let output = finish(
        &frame,
        dimensions,
        metadata,
        encoding,
        include_image,
        &marks,
    )?;
    session.capture = Some(CaptureProof {
        id,
        target: Some(a.target),
        display: a.display,
        bounds,
        region,
        frame,
        image: size,
        taken,
    });
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A synthetic 1920x1080 desktop: flat panels, a gradient title bar,
    /// dense "text" rows and a noisy photo-like quarter, roughly like real
    /// screen content.
    fn synthetic_frame(width: u32, height: u32) -> Screenshot {
        let mut pixels = Vec::with_capacity((width * height * 3) as usize);
        let mut seed = 0x2545_f491_u32;
        for y in 0..height {
            for x in 0..width {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let noise = (seed >> 28) as u8;
                let px = if x >= width / 2 && y >= height / 2 {
                    [
                        ((x * 200 / width) as u8).wrapping_add(noise),
                        ((y * 200 / height) as u8).wrapping_add(noise),
                        120u8.wrapping_add(noise),
                    ]
                } else if y < 32 {
                    [(x * 255 / width) as u8, 80, 160]
                } else if (y / 18) % 3 == 0 && (x / 7 + y) % 5 < 2 && x % 600 < 520 {
                    [20, 20, 20]
                } else if x < 280 {
                    [243, 243, 243]
                } else {
                    [255, 255, 255]
                };
                pixels.extend_from_slice(&px);
            }
        }
        Screenshot {
            width,
            height,
            pixels,
        }
    }

    #[test]
    fn png_result_is_lossless_and_structured() {
        let frame = synthetic_frame(64, 48);
        let r = image_result(&frame, json!({"capture_id":"c1"}), Encoding::Png).unwrap();
        assert_eq!(
            r["structuredContent"],
            json!({"capture_id":"c1","format":"png"})
        );
        assert_eq!(r["content"][1]["mimeType"], "image/png");
        let data = base64::engine::general_purpose::STANDARD
            .decode(r["content"][1]["data"].as_str().unwrap())
            .unwrap();
        let decoded = image::load_from_memory(&data).unwrap().to_rgb8();
        assert_eq!(decoded.into_raw(), frame.pixels);
        let mut bad = frame;
        bad.pixels.pop();
        assert!(image_result(&bad, json!({}), Encoding::Png).is_err());
    }

    #[test]
    fn jpeg_result_is_smaller_and_keeps_dimensions() {
        let frame = synthetic_frame(256, 144);
        let png = image_result(&frame, json!({}), Encoding::Png).unwrap();
        let jpeg = image_result(&frame, json!({}), Encoding::Jpeg(75)).unwrap();
        assert_eq!(jpeg["content"][1]["mimeType"], "image/jpeg");
        assert_eq!(jpeg["structuredContent"]["format"], "jpeg");
        let data = |r: &Value| {
            base64::engine::general_purpose::STANDARD
                .decode(r["content"][1]["data"].as_str().unwrap())
                .unwrap()
        };
        let (png, jpeg) = (data(&png), data(&jpeg));
        assert!(jpeg.len() < png.len());
        let decoded = image::load_from_memory(&jpeg).unwrap().to_rgb8();
        assert_eq!(decoded.dimensions(), (256, 144));
    }

    #[test]
    fn bad_capture_arguments_fail_before_any_effect() {
        let mut s = Session::default();
        for (name, args) in [
            ("capture", json!({"target":"w1-0","marks":"yes"})),
            ("capture", json!({"target":"w1-0","format":"gif"})),
            ("capture", json!({"target":"w1-0","quality":50})),
            (
                "capture",
                json!({"target":"w1-0","format":"jpeg","quality":0}),
            ),
            ("display_capture", json!({"display":"d1","format":"gif"})),
            ("display_capture", json!({"display":"d1","marks":true})),
            ("display_capture", json!({"display":"d1","quality":90})),
        ] {
            let error = call(&mut s, name, args.clone(), &|| Ok(()), true).unwrap_err();
            let code = crate::mcp::errors::report(&error).code;
            assert_eq!(
                code,
                autogui_protocol::ErrorCode::InvalidArgument,
                "{name} {args}: {error}"
            );
        }
        assert!(s.capture.is_none());
    }

    #[test]
    fn format_and_quality_parsing() {
        assert_eq!(Encoding::parse(None, None).unwrap(), Encoding::Png);
        assert_eq!(Encoding::parse(Some("png"), None).unwrap(), Encoding::Png);
        assert_eq!(
            Encoding::parse(Some("jpeg"), None).unwrap(),
            Encoding::Jpeg(75)
        );
        assert_eq!(
            Encoding::parse(Some("jpeg"), Some(100)).unwrap(),
            Encoding::Jpeg(100)
        );
        for (format, quality) in [
            (Some("gif"), None),
            (Some("jpeg"), Some(0)),
            (Some("jpeg"), Some(101)),
            (None, Some(80)),
            (Some("png"), Some(80)),
        ] {
            assert!(
                matches!(
                    Encoding::parse(format, quality),
                    Err(Error::InvalidArgument(_))
                ),
                "{format:?} {quality:?}"
            );
        }
    }

    #[test]
    fn metadata_only_preserves_scaled_coordinates_and_format() {
        let frame = synthetic_frame(640, 480);
        let size = image_size(&frame, Some(320)).unwrap();
        for enc in [Encoding::Png, Encoding::Jpeg(75)] {
            let mut meta = json!({"capture_id":"c8"});
            image_metadata(&mut meta, size, Rect::new(0, 0, 640, 480));
            let plain = finish(&frame, size, meta.clone(), enc, false, &[]).unwrap();
            let wire = finish(&frame, size, meta, enc, true, &[]).unwrap();
            assert_eq!(plain["structuredContent"], wire["structuredContent"]);
            assert_eq!(plain["content"].as_array().unwrap().len(), 1);
            assert_eq!(wire["content"][1]["type"], "image");
        }
    }

    #[test]
    fn max_width_downscales_only_wider_frames_and_rejects_bad_values() {
        let frame = synthetic_frame(1000, 601);
        for max in [None, Some(1000), Some(4096)] {
            let size = image_size(&frame, max).unwrap();
            assert!(matches!(
                agent_image(&frame, size).unwrap(),
                Cow::Borrowed(_)
            ));
        }
        let size = image_size(&frame, Some(500)).unwrap();
        let small = agent_image(&frame, size).unwrap();
        assert_eq!((small.width, small.height), (500, 301));
        assert_eq!(small.pixels.len(), 500 * 301 * 3);
        for bad in [0, 255, 16_385] {
            assert!(matches!(
                image_size(&frame, Some(bad)),
                Err(Error::InvalidArgument(_))
            ));
            assert!(check_max_width(Some(bad)).is_err());
        }
        assert!(check_max_width(None).is_ok());
        let mut metadata = json!({});
        image_metadata(&mut metadata, size, Rect::new(0, 0, 1000, 601));
        assert_eq!(metadata["image"], json!({"width":500,"height":301}));
        assert_eq!(metadata["scale"], json!(0.5));
    }

    /// Control-layer reads (capture, the locate poll's capture and scan) run
    /// without `Settings::pause` and leave it unchanged; the library API
    /// itself still pauses.
    #[test]
    fn control_reads_skip_the_pause_and_restore_it() {
        use autogui::{AutoGui, FakeBackend, Rgb};
        use std::time::Duration;
        let mut fake = FakeBackend::new(64, 48);
        fake.screen.set_pixel(20, 10, Rgb::new(255, 0, 0)).unwrap();
        let mut gui = AutoGui::with_fake(fake);
        let pause = Duration::from_millis(300);
        gui.settings_mut().pause = pause;
        let start = Instant::now();
        let frame = capture_region(&mut gui, None, Rect::new(16, 8, 8, 4)).unwrap();
        let needle = frame.region(Rect::new(4, 2, 1, 1)).unwrap();
        let region = Rect::new(0, 0, 64, 48);
        let found = crate::cli::read_matches(&mut gui, None, region, &needle, None).unwrap();
        // Before: three pauses (two captures and one scan), at least 900 ms.
        assert!(start.elapsed() < pause, "{:?}", start.elapsed());
        assert_eq!(found, vec![Rect::new(20, 10, 1, 1)]);
        assert_eq!(gui.settings().pause, pause);
        let start = Instant::now();
        gui.screenshot_region(Rect::new(0, 0, 4, 4)).unwrap();
        assert!(start.elapsed() >= pause);
    }

    /// Covered targets get a non-retryable refusal with a recovery hint.
    #[test]
    fn covered_refusals_are_not_retryable_and_explain_why() {
        for message in [
            crate::cover::COVERED_CAPTURE,
            super::super::input::COVERED_INPUT,
            crate::cover::COVERED_IMAGE,
        ] {
            let report = crate::mcp::errors::report(&Error::PermissionDenied(message));
            assert_eq!(report.code, autogui_protocol::ErrorCode::PermissionDenied);
            assert!(!report.retryable, "{message}");
            assert!(
                report.text().contains("a window in front of the target"),
                "{message}"
            );
        }
    }

    /// cargo test --release -p autogui-control-core png_encode_bench -- --ignored --nocapture
    #[test]
    #[ignore = "benchmark; run in release"]
    fn png_encode_bench() {
        use image::codecs::png::{CompressionType, FilterType};
        let frame = synthetic_frame(1920, 1080);
        let time = |label: &str, encode: &dyn Fn() -> usize| {
            let start = Instant::now();
            let mut bytes = 0;
            for _ in 0..5 {
                bytes = encode();
            }
            println!(
                "{label}: {:.1} ms, {bytes} bytes",
                start.elapsed().as_secs_f64() * 1000.0 / 5.0
            );
        };
        time("write_to (previous)", &|| {
            let rgb =
                image::RgbImage::from_raw(frame.width, frame.height, frame.pixels.clone()).unwrap();
            let mut bytes = std::io::Cursor::new(Vec::new());
            rgb.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
            bytes.into_inner().len()
        });
        for (label, level, filter) in [
            ("fast/adaptive", CompressionType::Fast, FilterType::Adaptive),
            ("fast/sub", CompressionType::Fast, FilterType::Sub),
            (
                "level1/sub (used)",
                CompressionType::Level(1),
                FilterType::Sub,
            ),
            (
                "level1/adaptive",
                CompressionType::Level(1),
                FilterType::Adaptive,
            ),
            (
                "default/adaptive",
                CompressionType::Default,
                FilterType::Adaptive,
            ),
        ] {
            time(label, &|| {
                encode_png(frame.width, frame.height, &frame.pixels, level, filter)
                    .unwrap()
                    .len()
            });
        }
    }
}
