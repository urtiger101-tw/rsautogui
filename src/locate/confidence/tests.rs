use super::*;
use crate::types::Rgb;

fn noise(width: u32, height: u32, seed: u32) -> Screenshot {
    let mut state = seed;
    let pixels = (0..width * height * 3)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            (state >> 8) as u8
        })
        .collect();
    Screenshot {
        width,
        height,
        pixels,
    }
}

/// A flat background with low-contrast blocks, a planted copy of the
/// needle, and a noisy near-copy, so thresholds separate real candidates.
fn scene(width: u32, height: u32, needle: &Screenshot, gray_ui: bool) -> Screenshot {
    let mut hay = if gray_ui {
        Screenshot::solid(width, height, Rgb::new(236, 236, 236))
    } else {
        noise(width, height, 99)
    };
    for y in 0..needle.height as i32 {
        for x in 0..needle.width as i32 {
            let color = needle.get_pixel(x, y).unwrap();
            hay.set_pixel(x + 7, y + 5, color).unwrap();
            let noisy = Rgb::new(
                color.r.saturating_add(((x * 7 + y) % 9) as u8),
                color.g,
                color.b.saturating_sub(((x + y * 3) % 5) as u8),
            );
            hay.set_pixel(
                width as i32 - needle.width as i32 - 3 + x,
                height as i32 - needle.height as i32 - 2 + y,
                noisy,
            )
            .unwrap();
        }
    }
    hay
}

fn cases() -> Vec<(Screenshot, Screenshot)> {
    let needle = noise(20, 12, 7);
    let mut flat = Screenshot::solid(16, 9, Rgb::new(120, 130, 140));
    flat.set_pixel(3, 3, Rgb::new(121, 130, 140)).unwrap();
    let constant = Screenshot::solid(18, 10, Rgb::new(236, 236, 236));
    vec![
        (scene(210, 150, &needle, false), needle.clone()),
        (scene(333, 177, &needle, true), needle.clone()),
        (scene(150, 120, &flat, true), flat.clone()),
        (scene(160, 110, &constant, true), constant),
        // An odd tile count leaves one tile without an inverse partner.
        (scene(180, 60, &needle, false), needle.clone()),
        // Odd sizes exercise partial tiles and non power-of-two FFTs.
        (scene(401, 97, &needle, false), needle),
    ]
}

#[test]
fn window_statistics_match_integral_tables_exactly() {
    for (hay, needle) in cases() {
        for gray in [false, true] {
            let template = Template::new(&needle, gray);
            let reference =
                reference::patch_statistics(&hay, &needle, &template, &mut || Ok(())).unwrap();
            let (columns, rows) = (
                (hay.width - needle.width + 1) as usize,
                (hay.height - needle.height + 1) as usize,
            );
            let mut out = Vec::new();
            window_statistics(
                &hay,
                &needle,
                &template,
                (0, 0, columns, rows),
                &mut Windows::default(),
                &mut out,
            );
            assert_eq!(out, reference);
            // An interior rectangle matches the same positions.
            let mut part = Vec::new();
            window_statistics(
                &hay,
                &needle,
                &template,
                (3, 4, 17, 9),
                &mut Windows::default(),
                &mut part,
            );
            for (i, value) in part.iter().enumerate() {
                assert_eq!(*value, reference[(4 + i / 17) * columns + 3 + i % 17]);
            }
        }
    }
}

#[test]
fn tiled_correlation_matches_full_frame_fft() {
    for (hay, needle) in cases() {
        for gray in [false, true] {
            let template = Template::new(&needle, gray);
            if template.variance <= 1e-9 {
                continue;
            }
            let reference =
                reference::cross_correlation(&hay, &needle, &template, &mut || Ok(())).unwrap();
            let columns = (hay.width - needle.width + 1) as usize;
            let mut tiled = vec![f64::NAN; reference.len()];
            let tiles = tiled_correlation(
                &hay,
                &needle,
                &template,
                Vec::new,
                |found: &mut Vec<(usize, f64)>, x0, y0, w, _, values: &[f64]| {
                    for (i, value) in values.iter().enumerate() {
                        found.push(((y0 + i / w) * columns + x0 + i % w, *value));
                    }
                },
                &mut || Ok(()),
            )
            .unwrap();
            for (index, value) in tiles.into_iter().flatten() {
                assert!(tiled[index].is_nan(), "position emitted twice");
                tiled[index] = value;
            }
            let magnitude = reference.iter().fold(1.0f64, |m, v| m.max(v.abs()));
            for (a, b) in tiled.iter().zip(&reference) {
                assert!((a - b).abs() <= magnitude * 1e-9, "{a} vs {b}");
            }
        }
    }
}

#[test]
fn search_matches_reference_implementation() {
    for (hay, needle) in cases() {
        for gray in [false, true] {
            for threshold in [0.5, 0.8, 0.95, 0.999, 1.0] {
                let expected =
                    reference::search(&hay, &needle, gray, threshold, &mut || Ok(())).unwrap();
                let actual = search(&hay, &needle, gray, threshold, &mut || Ok(())).unwrap();
                assert_eq!(actual, expected, "gray={gray} threshold={threshold}");
            }
        }
    }
}

#[test]
fn fft_search_stops_on_fail_safe() {
    let (hay, needle) = cases().remove(0);
    let mut calls = 0;
    let result = search(&hay, &needle, false, 0.9, &mut || {
        calls += 1;
        if calls == 4 {
            Err(crate::error::Error::FailSafe(crate::types::Point::new(
                0, 0,
            )))
        } else {
            Ok(())
        }
    });
    assert!(matches!(result, Err(crate::error::Error::FailSafe(_))));
}
