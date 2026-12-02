//! `capture` and `display_capture`: lossless PNG results, `max_width`
//! scaling and the single-use capture proof for pointer tools.
use super::input::CaptureProof;
use super::session::{Session, decode, rect};
use crate::cli::{active, capture_region, screen_region};
use autogui::{Error, Rect, Result, Screenshot};
use base64::Engine;
use serde::Deserialize;
use serde_json::{Value, json};
use std::time::Instant;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Target {
    target: String,
    display: Option<String>,
    max_width: Option<u32>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CaptureRect {
    left: i32,
    top: i32,
    width: i32,
    height: i32,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DisplayCapture {
    display: String,
    region: Option<CaptureRect>,
    max_width: Option<u32>,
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
fn png(frame: Screenshot, metadata: Value) -> Result<Value> {
    let expected = u64::from(frame.width) * u64::from(frame.height) * 3;
    if frame.width == 0 || frame.height == 0 || frame.pixels.len() as u64 != expected {
        return Err(Error::InvalidArgument("invalid frame"));
    }
    let bytes = encode_png(
        frame.width,
        frame.height,
        &frame.pixels,
        image::codecs::png::CompressionType::Level(1),
        image::codecs::png::FilterType::Sub,
    )?;
    if bytes.len() > 12 * 1024 * 1024 {
        return Err(Error::InvalidArgument(
            "PNG exceeds 12 MiB; request a smaller region",
        ));
    }
    // Image tools keep the image block; the metadata is also structured.
    Ok(
        json!({"content":[{"type":"text","text":metadata.to_string()},
        {"type":"image","mimeType":"image/png","data":base64::engine::general_purpose::STANDARD.encode(bytes)}],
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
fn agent_image(frame: &Screenshot, max_width: Option<u32>) -> Result<Screenshot> {
    check_max_width(max_width)?;
    let Some(max_width) = max_width.filter(|&w| frame.width > w) else {
        return Ok(frame.clone());
    };
    let height = (u64::from(frame.height) * u64::from(max_width) + u64::from(frame.width) / 2)
        / u64::from(frame.width);
    let height = u32::try_from(height.max(1))
        .map_err(|_| Error::InvalidArgument("image dimensions overflow"))?;
    let source = image::ImageBuffer::<image::Rgb<u8>, &[u8]>::from_raw(
        frame.width,
        frame.height,
        frame.pixels.as_slice(),
    )
    .ok_or(Error::InvalidArgument("invalid frame"))?;
    let scaled = image::imageops::thumbnail(&source, max_width, height);
    Screenshot::new(max_width, height, scaled.into_raw())
}
/// Image size and scale metadata shared by both capture tools.
fn image_metadata(metadata: &mut Value, image: &Screenshot, region: Rect) {
    metadata["image"] = json!({"width":image.width,"height":image.height});
    metadata["scale"] = json!(f64::from(image.width) / f64::from(region.width.max(1)));
}

/// Runs `capture` or `display_capture`.
pub(super) fn call(
    session: &mut Session,
    name: &str,
    args: Value,
    check: &dyn Fn() -> Result<()>,
) -> Result<Value> {
    match name {
        "capture" => capture(session, args, check),
        "display_capture" => display_capture(session, args, check),
        _ => Err(Error::InvalidArgument("unknown tool")),
    }
}

fn display_capture(
    session: &mut Session,
    args: Value,
    check: &dyn Fn() -> Result<()>,
) -> Result<Value> {
    let a: DisplayCapture = decode(args)?;
    let display = session.display(&a.display)?;
    let region = a
        .region
        .map(|r| Rect::new(r.left, r.top, r.width, r.height))
        .unwrap_or(display.bounds());
    if region.width <= 0
        || region.height <= 0
        || i64::from(region.width) * i64::from(region.height) > 16_777_216
    {
        return Err(Error::InvalidArgument(
            "capture region must be positive and at most 16 megapixels",
        ));
    }
    check_max_width(a.max_width)?;
    check()?;
    let frame = session.gui()?.screenshot_display_region(&display, region)?;
    check()?;
    let image = agent_image(&frame, a.max_width)?;
    let id = session.next_capture_id()?;
    let taken = Instant::now();
    let mut metadata = json!({"display":a.display,"device_name":display.name(),"region":rect(region),"coordinates":"windows desktop physical pixels","capture_id":id,"pointer_coordinates":"image-relative pixels of the returned PNG; origin at its top-left; use with display (not target)","expires_in_seconds":60,"single_use":true});
    image_metadata(&mut metadata, &image, region);
    let size = (to_i32(image.width)?, to_i32(image.height)?);
    let output = png(image, metadata)?;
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

fn capture(session: &mut Session, args: Value, check: &dyn Fn() -> Result<()>) -> Result<Value> {
    let a: Target = decode(args)?;
    check_max_width(a.max_width)?;
    let display = a
        .display
        .as_deref()
        .map(|key| session.display(key))
        .transpose()?;
    let window = session.target(&a.target)?;
    check()?;
    window.activate()?;
    active(&window)?;
    let bounds = window.box_rect()?;
    check()?;
    let region = screen_region(session.gui()?, &window, display.as_ref())?;
    if i64::from(region.width) * i64::from(region.height) > 16_777_216 {
        return Err(Error::InvalidArgument(
            "capture exceeds 16 megapixels; resize window",
        ));
    }
    let frame = capture_region(session.gui()?, display.as_ref(), region)?;
    active(&window)?;
    if bounds != window.box_rect()? {
        return Err(Error::InvalidArgument("window moved during capture; retry"));
    }
    check()?;
    let image = agent_image(&frame, a.max_width)?;
    let id = session.next_capture_id()?;
    let taken = Instant::now();
    let mut metadata = json!({"target":a.target,"display":a.display,"region":rect(region),"coordinates":"windows desktop physical pixels","capture_id":id,"pointer_coordinates":"image-relative pixels of the returned PNG; origin at its top-left","expires_in_seconds":60,"single_use":true});
    image_metadata(&mut metadata, &image, region);
    let size = (to_i32(image.width)?, to_i32(image.height)?);
    let output = png(image, metadata)?;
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
        let r = png(frame.clone(), json!({"capture_id":"c1"})).unwrap();
        assert_eq!(r["structuredContent"], json!({"capture_id":"c1"}));
        assert_eq!(r["content"][1]["mimeType"], "image/png");
        let data = base64::engine::general_purpose::STANDARD
            .decode(r["content"][1]["data"].as_str().unwrap())
            .unwrap();
        let decoded = image::load_from_memory(&data).unwrap().to_rgb8();
        assert_eq!(decoded.into_raw(), frame.pixels);
        let mut bad = frame;
        bad.pixels.pop();
        assert!(png(bad, json!({})).is_err());
    }

    #[test]
    fn max_width_downscales_only_wider_frames_and_rejects_bad_values() {
        let frame = synthetic_frame(1000, 601);
        assert_eq!(agent_image(&frame, None).unwrap(), frame);
        assert_eq!(agent_image(&frame, Some(1000)).unwrap(), frame);
        assert_eq!(agent_image(&frame, Some(4096)).unwrap(), frame);
        let small = agent_image(&frame, Some(500)).unwrap();
        assert_eq!((small.width, small.height), (500, 301));
        assert_eq!(small.pixels.len(), 500 * 301 * 3);
        for bad in [0, 255, 16_385] {
            assert!(matches!(
                agent_image(&frame, Some(bad)),
                Err(Error::InvalidArgument(_))
            ));
            assert!(check_max_width(Some(bad)).is_err());
        }
        assert!(check_max_width(None).is_ok());
        let mut metadata = json!({});
        image_metadata(&mut metadata, &small, Rect::new(0, 0, 1000, 601));
        assert_eq!(metadata["image"], json!({"width":500,"height":301}));
        assert_eq!(metadata["scale"], json!(0.5));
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
