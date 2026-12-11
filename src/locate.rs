use std::collections::HashMap;
use std::time::{Duration, Instant};

use crate::error::{Error, Result};
use crate::types::Point;
use crate::types::{Rect, Screenshot, center};
use parallel::parallel;

#[cfg(feature = "opencv")]
mod confidence;
mod parallel;

#[derive(Clone, Debug)]
pub struct LocateOptions {
    pub grayscale: bool,
    pub confidence: Option<f32>,
    pub region: Option<Rect>,
    pub min_search_time: Duration,
}

impl Default for LocateOptions {
    fn default() -> Self {
        Self {
            grayscale: false,
            confidence: None,
            region: None,
            min_search_time: Duration::from_millis(0),
        }
    }
}

pub(crate) fn luma(pixel: &[u8]) -> u8 {
    ((pixel[0] as u32 * 299 + pixel[1] as u32 * 587 + pixel[2] as u32 * 114) / 1000) as u8
}

fn pixel_key(pixel: &[u8], grayscale: bool) -> u32 {
    if grayscale {
        luma(pixel) as u32
    } else {
        pixel[0] as u32 | (pixel[1] as u32) << 8 | (pixel[2] as u32) << 16
    }
}

/// Packed pixels for exact comparison: RGB bytes, or one luma byte per pixel.
fn plane<'a>(
    image: &'a Screenshot,
    gray: bool,
    check: &mut dyn FnMut() -> Result<()>,
) -> Result<std::borrow::Cow<'a, [u8]>> {
    if !gray {
        return Ok(std::borrow::Cow::Borrowed(&image.pixels));
    }
    let width = image.width as usize;
    let mut plane = vec![0u8; image.pixels.len() / 3];
    if width > 0 {
        let rows = plane
            .chunks_mut(width)
            .zip(image.pixels.chunks(width * 3))
            .collect();
        parallel(
            rows,
            image.pixels.len(),
            || (),
            |_, (out, pixels): (&mut [u8], &[u8])| {
                for (cell, pixel) in out.iter_mut().zip(pixels.as_chunks::<3>().0) {
                    *cell = luma(pixel);
                }
            },
            check,
        )?;
    }
    Ok(std::borrow::Cow::Owned(plane))
}

fn search_exact(
    hay: &Screenshot,
    needle: &Screenshot,
    gray: bool,
    check: &mut dyn FnMut() -> Result<()>,
) -> Result<Vec<Rect>> {
    if needle.width == 0
        || needle.height == 0
        || needle.width > hay.width
        || needle.height > hay.height
    {
        return Ok(Vec::new());
    }
    let hay_plane = plane(hay, gray, check)?;
    let needle_plane = plane(needle, gray, check)?;
    if gray {
        scan::<1>(hay, needle, &hay_plane, &needle_plane, gray, check)
    } else {
        scan::<3>(hay, needle, &hay_plane, &needle_plane, gray, check)
    }
}

/// Scan each row for an anchor pixel (the needle's rarest colour), then compare
/// whole needle rows (memcmp), starting with the anchor's row. Rows run in
/// ordered bands, so hits stay in raster order.
fn scan<const N: usize>(
    hay: &Screenshot,
    needle: &Screenshot,
    hay_plane: &[u8],
    needle_plane: &[u8],
    gray: bool,
    check: &mut dyn FnMut() -> Result<()>,
) -> Result<Vec<Rect>> {
    let mut hits = Vec::new();
    let (hay_w, nw, nh) = (
        hay.width as usize,
        needle.width as usize,
        needle.height as usize,
    );
    let columns = hay_w - nw + 1;
    let rows = hay.height as usize - nh + 1;
    let mut frequencies = HashMap::<u32, usize>::new();
    for pixel in needle.pixels.as_chunks::<3>().0.iter() {
        *frequencies.entry(pixel_key(pixel, gray)).or_default() += 1;
    }
    let anchor = needle
        .pixels
        .as_chunks::<3>()
        .0
        .iter()
        .enumerate()
        .min_by_key(|(_, pixel)| {
            frequencies
                .get(&pixel_key(*pixel, gray))
                .copied()
                .unwrap_or(usize::MAX)
        });
    let Some((anchor_index, _)) = anchor else {
        return Ok(hits);
    };
    let (anchor_x, anchor_y) = (anchor_index % nw, anchor_index / nw);
    let Some(anchor_pixel) = needle_plane
        .get(anchor_index * N..anchor_index * N + N)
        .and_then(|p| <[u8; N]>::try_from(p).ok())
    else {
        return Ok(hits);
    };
    let (hay_stride, needle_stride) = (hay_w * N, nw * N);
    let needle_row = |ny: usize| needle_plane.get(ny * needle_stride..(ny + 1) * needle_stride);
    let matches = |x: usize, y: usize| {
        (anchor_y..nh).chain(0..anchor_y).all(|ny| {
            let start = (y + ny) * hay_stride + x * N;
            hay_plane.get(start..start + needle_stride) == needle_row(ny)
        })
    };
    let bands = parallel(
        (0..rows).collect(),
        rows * columns,
        Vec::new,
        |hits: &mut Vec<Rect>, y: usize| {
            let start = (y + anchor_y) * hay_stride + anchor_x * N;
            let Some(line) = hay_plane.get(start..start + columns * N) else {
                return;
            };
            for (x, pixel) in line.as_chunks::<N>().0.iter().enumerate() {
                if *pixel == anchor_pixel && matches(x, y) {
                    hits.push(Rect::new(x as i32, y as i32, nw as i32, nh as i32));
                }
            }
        },
        check,
    )?;
    hits.extend(bands.into_iter().flatten());
    suppress_overlap(hits, check)
}

fn suppress_overlap(hits: Vec<Rect>, check: &mut dyn FnMut() -> Result<()>) -> Result<Vec<Rect>> {
    if hits
        .first()
        .is_some_and(|rect| rect.width == 1 && rect.height == 1)
    {
        check()?;
        return Ok(hits);
    }
    let mut kept: Vec<Rect> = Vec::new();
    let mut grid = HashMap::<(i32, i32), Vec<usize>>::new();
    for (index, h) in hits.into_iter().enumerate() {
        if index % 1024 == 0 {
            check()?;
        }
        let cell = (h.left.div_euclid(h.width), h.top.div_euclid(h.height));
        let overlaps = (-1..=1).any(|dy| {
            (-1..=1).any(|dx| {
                grid.get(&(cell.0 + dx, cell.1 + dy))
                    .is_some_and(|indices| indices.iter().any(|&i| kept[i].iou(&h) > 0.3))
            })
        });
        if overlaps {
            continue;
        }
        grid.entry(cell).or_default().push(kept.len());
        kept.push(h);
    }
    Ok(kept)
}

#[cfg(test)]
pub fn locate_in(
    needle: &Screenshot,
    haystack: &Screenshot,
    opt: &LocateOptions,
    raise_not_found: bool,
) -> Result<Option<Rect>> {
    Ok(locate_all_in(needle, haystack, opt, raise_not_found)?
        .into_iter()
        .next())
}

#[cfg(test)]
pub fn locate_all_in(
    needle: &Screenshot,
    haystack: &Screenshot,
    opt: &LocateOptions,
    raise_not_found: bool,
) -> Result<Vec<Rect>> {
    locate_all_checked(needle, haystack, opt, raise_not_found, &mut || Ok(()))
}

pub(crate) fn locate_all_checked(
    needle: &Screenshot,
    haystack: &Screenshot,
    opt: &LocateOptions,
    raise_not_found: bool,
    check: &mut dyn FnMut() -> Result<()>,
) -> Result<Vec<Rect>> {
    validate_screenshot(needle)?;
    validate_screenshot(haystack)?;
    if opt.confidence.is_some_and(|c| !(0.0..=1.0).contains(&c)) {
        return Err(Error::InvalidArgument("confidence must be 0.0..=1.0"));
    }
    #[cfg(not(feature = "opencv"))]
    if opt.confidence.is_some() {
        return Err(Error::FeatureDisabled("opencv"));
    }
    check()?;
    let cropped;
    let (search, offset) = if let Some(region) = opt.region {
        let bounds = Rect::new(0, 0, haystack.width as i32, haystack.height as i32);
        let clipped = region
            .intersect(&bounds)
            .ok_or(Error::InvalidArgument("region does not intersect image"))?;
        cropped = haystack.region(clipped)?;
        (&cropped, Point::new(clipped.left, clipped.top))
    } else {
        (haystack, Point::new(0, 0))
    };
    if needle.width > search.width || needle.height > search.height {
        return Err(Error::InvalidArgument("needle larger than search region"));
    }
    let mut hits = match opt.confidence {
        #[cfg(feature = "opencv")]
        Some(threshold) => confidence::search(search, needle, opt.grayscale, threshold, check)?,
        _ => search_exact(search, needle, opt.grayscale, check)?,
    };
    for hit in &mut hits {
        hit.left += offset.x;
        hit.top += offset.y;
    }
    if hits.is_empty() && raise_not_found {
        Err(Error::ImageNotFound)
    } else {
        Ok(hits)
    }
}

fn validate_screenshot(image: &Screenshot) -> Result<()> {
    if image.width == 0 || image.height == 0 {
        return Err(Error::InvalidArgument("image dimensions must be positive"));
    }
    if image.width > i32::MAX as u32 || image.height > i32::MAX as u32 {
        return Err(Error::InvalidArgument(
            "image dimensions exceed coordinate range",
        ));
    }
    let expected = (image.width as usize)
        .checked_mul(image.height as usize)
        .and_then(|pixels| pixels.checked_mul(3))
        .ok_or(Error::InvalidArgument("image dimensions overflow"))?;
    if expected != image.pixels.len() {
        return Err(Error::InvalidArgument("invalid screenshot pixel buffer"));
    }
    Ok(())
}

pub fn locate_until(
    mut scan: impl FnMut() -> Result<Vec<Rect>>,
    min_search_time: Duration,
    raise_not_found: bool,
) -> Result<Vec<Rect>> {
    let start = Instant::now();
    loop {
        let hits = scan()?;
        if !hits.is_empty() {
            return Ok(hits);
        }
        if start.elapsed() >= min_search_time {
            return if raise_not_found {
                Err(Error::ImageNotFound)
            } else {
                Ok(vec![])
            };
        }
        std::thread::sleep(
            Duration::from_millis(50).min(min_search_time.saturating_sub(start.elapsed())),
        );
    }
}

#[allow(dead_code)]
pub fn first_center(hits: &[Rect]) -> Option<crate::types::Point> {
    hits.first().copied().map(center)
}

#[cfg(test)]
mod tests;
