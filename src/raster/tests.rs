//! Finished pictures read back, from files this crate writes, one PNG encoder that follows the
//! standard's words, and other programs' files.

use super::*;
use crate::{Format, Source, inspect};
use googletest::prelude::*;
use rstest::rstest;

/// The light of a picture, 1 its white.
fn light(raw: &Raw) -> Vec<f32> {
    match &raw.floats {
        Some(floats) => floats.iter().map(|v| v / 65535.0).collect(),
        None => raw.data.iter().map(|&v| f32::from(v) / 65535.0).collect(),
    }
}

fn apart(a: &[f32], b: &[f32]) -> f32 {
    assert_eq!(a.len(), b.len());
    a.iter()
        .zip(b)
        .map(|(a, b)| (a - b).abs())
        .fold(0.0, f32::max)
}

fn bytes(hex: &str) -> Vec<u8> {
    let digit = |at: usize| u8::from_str_radix(&hex[at..at + 2], 16).unwrap();
    (0..hex.len()).step_by(2).map(digit).collect()
}

fn png_of(parts: &[(&[u8; 4], Vec<u8>)]) -> Vec<u8> {
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    for (name, body) in parts {
        out.extend((body.len() as u32).to_be_bytes());
        out.extend_from_slice(*name);
        out.extend(body);
        // Nothing looks at the sum.
        out.extend([0; 4]);
    }
    out
}

/// A picture of `kind` and `bits`, its samples counted up; each row by the next filter.
fn png_file(
    kind: u8,
    bits: u8,
    interlaced: bool,
    w: usize,
    h: usize,
    more: &[(&[u8; 4], Vec<u8>)],
) -> (Vec<u8>, impl Fn(usize, usize, usize) -> u16 + use<>) {
    let per = [1, 0, 3, 1, 2, 0, 4][usize::from(kind)];
    let most = ((1u32 << bits) - 1) as usize;
    let value = move |x: usize, y: usize, c: usize| {
        ((x * 7 + y * 13 + c * 5 + x * y) * 311 % (most + 1)) as u16
    };
    let step = (per * usize::from(bits)).div_ceil(8);
    let mut data = Vec::new();
    // The order the standard draws for each eight by eight pixels.
    const ORDER: [&[u8; 8]; 8] = [
        b"16462646",
        b"77777777",
        b"56565656",
        b"77777777",
        b"36463646",
        b"77777777",
        b"56565656",
        b"77777777",
    ];
    let passes: Vec<u8> = if interlaced {
        (b'1'..=b'7').collect()
    } else {
        vec![b'0']
    };
    let mut filter = 0;
    for pass in passes {
        let own = |x: usize, y: usize| pass == b'0' || ORDER[y % 8][x % 8] == pass;
        let mut above: Vec<u8> = Vec::new();
        for y in 0..h {
            let xs: Vec<usize> = (0..w).filter(|&x| own(x, y)).collect();
            if xs.is_empty() {
                continue;
            }
            let mut text = String::new();
            for x in xs {
                for c in 0..per {
                    text += &format!("{:0n$b}", value(x, y, c), n = usize::from(bits));
                }
            }
            let row: Vec<u8> = text
                .as_bytes()
                .chunks(8)
                .map(|b| {
                    u8::from_str_radix(&format!("{:0<8}", std::str::from_utf8(b).unwrap()), 2)
                        .unwrap()
                })
                .collect();
            above.resize(row.len(), 0);
            data.push(filter);
            for i in 0..row.len() {
                let left = if i >= step { row[i - step] } else { 0 };
                let corner = if i >= step { above[i - step] } else { 0 };
                let (a, b, c) = (i32::from(left), i32::from(above[i]), i32::from(corner));
                let guess = match filter {
                    0 => 0,
                    1 => a,
                    2 => b,
                    3 => (a + b) / 2,
                    _ => *[a, b, c]
                        .iter()
                        .min_by_key(|&&v| (a + b - c - v).abs())
                        .unwrap(),
                };
                data.push(row[i].wrapping_sub(guess as u8));
            }
            above = row;
            filter = (filter + 1) % 5;
        }
    }
    let mut parts = vec![(
        b"IHDR",
        [
            &(w as u32).to_be_bytes()[..],
            &(h as u32).to_be_bytes(),
            &[bits, kind, 0, 0, interlaced.into()],
        ]
        .concat(),
    )];
    parts.extend(more.iter().cloned());
    let packed = miniz_oxide::deflate::compress_to_vec_zlib(&data, 6);
    // In two parts, as an encoder may.
    let (one, two) = packed.split_at(packed.len() / 2);
    parts.extend([
        (b"IDAT", one.to_vec()),
        (b"IDAT", two.to_vec()),
        (b"IEND", vec![]),
    ]);
    (png_of(&parts), value)
}

#[rstest]
fn every_png_is_read(
    #[values((0, 1), (0, 2), (0, 4), (0, 8), (0, 16), (2, 8), (2, 16), (3, 1), (3, 2), (3, 4), (3, 8), (4, 8), (4, 16), (6, 8), (6, 16))]
    of: (u8, u8),
    #[values(false, true)] interlaced: bool,
    #[values((23, 17), (1, 1), (5, 2))] (w, h): (usize, usize),
) {
    let (kind, bits) = of;
    let palette: Vec<u8> = (0..768u32).map(|i| (i * 97 % 256) as u8).collect();
    let more: &[(&[u8; 4], Vec<u8>)] = if kind == 3 {
        &[(b"PLTE", palette.clone())]
    } else {
        &[]
    };
    let (file, value) = png_file(kind, bits, interlaced, w, h, more);
    let raw = crate::decode(&file).unwrap();
    assert_eq!(
        (raw.width, raw.height, raw.source),
        (w, h, Source::Rendered)
    );
    let most = f32::from(((1u32 << bits) - 1) as u16);
    let mut want = Vec::new();
    for y in 0..h {
        for x in 0..w {
            for c in 0..3 {
                want.push(color::srgb_decode(match kind {
                    3 => f32::from(palette[usize::from(value(x, y, 0)) * 3 + c]) / 255.0,
                    0 | 4 => f32::from(value(x, y, 0)) / most,
                    _ => f32::from(value(x, y, c)) / most,
                }));
            }
        }
    }
    let off = apart(&light(&raw), &want);
    assert!(off < 1e-5, "{kind} {bits} {off}");
    let told = inspect(&file).unwrap();
    assert_eq!(
        (told.format, told.size, told.source),
        (Format::Png, Some((w, h)), Some(Source::Rendered))
    );
    // Cut short at any place it is an error or a picture, and never a panic.
    for end in 0..file.len() {
        let _ = crate::decode(&file[..end]);
    }
}

/// What a PNG says of its colours, in the order they count.
#[gtest]
fn a_pngs_colours_are_what_it_says() {
    let be = |v: &[u32]| -> Vec<u8> { v.iter().flat_map(|v| v.to_be_bytes()).collect() };
    let p3 = [31270, 32900, 68000, 32000, 26500, 69000, 15000, 6000];
    let of = |more: &[(&[u8; 4], Vec<u8>)]| {
        let (file, value) = png_file(2, 16, false, 9, 7, more);
        let raw = crate::decode(&file).unwrap();
        let v = [0, 1, 2].map(|c| f32::from(value(4, 3, c)) / 65535.0);
        let at = (3 * 9 + 4) * 3;
        (light(&raw)[at..at + 3].to_vec(), v)
    };
    let close = |(got, v): (Vec<f32>, [f32; 3]), want: &dyn Fn([f32; 3]) -> [f32; 3]| {
        expect_that!(apart(&got, &want(v)), lt(3e-4), "{got:?}");
    };
    let srgb = |v: [f32; 3]| v.map(color::srgb_decode);
    let from_p3 = |v| color::apply(&color::inverse(&color::p3_from_srgb()).unwrap(), v);
    close(of(&[]), &srgb);
    close(of(&[(b"gAMA", be(&[45455]))]), &srgb);
    close(of(&[(b"gAMA", be(&[100000]))]), &|v| v);
    close(of(&[(b"gAMA", be(&[50000]))]), &|v| v.map(|v| v * v));
    close(of(&[(b"gAMA", be(&[45455])), (b"cHRM", be(&p3))]), &|v| {
        from_p3(srgb(v))
    });
    close(of(&[(b"gAMA", be(&[100000])), (b"sRGB", vec![0])]), &srgb);
    close(
        of(&[(b"sRGB", vec![0]), (b"cICP", vec![12, 13, 0, 1])]),
        &|v| from_p3(srgb(v)),
    );
    let wide = |v| {
        color::apply(
            &color::inverse(&color::rgb_from_srgb(color::REC_2020, color::D65)).unwrap(),
            v,
        )
    };
    let relative = |(got, v): (Vec<f32>, [f32; 3]), want: &dyn Fn([f32; 3]) -> [f32; 3]| {
        for (g, w) in got.iter().zip(want(v)) {
            expect_that!(*g, near(w, 2e-3 * w.abs().max(0.1)), "{got:?}");
        }
    };
    relative(of(&[(b"cICP", vec![9, 16, 0, 1])]), &|v| {
        wide(v.map(hdr::from_pq))
    });
    relative(of(&[(b"cICP", vec![9, 18, 0, 1])]), &|v| {
        wide(hdr::from_hlg(v))
    });
    let (file, _) = png_file(2, 8, false, 9, 7, &[(b"cICP", vec![9, 1, 0, 1])]);
    expect_that!(
        crate::decode(&file),
        err(matches_pattern!(Error::Unsupported(_)))
    );
}

/// A profile of curves and primaries, by ICC's own layout.
fn profile(kind: &[u8; 4], tags: &[(&[u8; 4], Vec<u8>)]) -> Vec<u8> {
    let mut out = vec![0; 128];
    out[16..20].copy_from_slice(kind);
    out[20..24].copy_from_slice(b"XYZ ");
    out[36..40].copy_from_slice(b"acsp");
    out.extend((tags.len() as u32).to_be_bytes());
    let mut at = 132 + 12 * tags.len();
    for (name, body) in tags {
        out.extend_from_slice(*name);
        out.extend((at as u32).to_be_bytes());
        out.extend((body.len() as u32).to_be_bytes());
        at += body.len();
    }
    out.extend(tags.iter().flat_map(|t| t.1.clone()));
    out
}

#[gtest]
fn icc_curves_and_primaries_are_the_standards() {
    let fixed = |v: f32| ((v * 65536.0).round() as i32).to_be_bytes();
    let para = |kind: u16, p: &[f32]| {
        let head = [&b"para\0\0\0\0"[..], &kind.to_be_bytes(), &[0, 0]].concat();
        [head, p.iter().flat_map(|&v| fixed(v)).collect()].concat()
    };
    let curv = |v: &[u16]| {
        let head = [&b"curv\0\0\0\0"[..], &(v.len() as u32).to_be_bytes()].concat();
        [head, v.iter().flat_map(|v| v.to_be_bytes()).collect()].concat()
    };
    let grey = |curve: Vec<u8>| {
        let icc = profile(b"GRAY", &[(b"kTRC", curve)]);
        Colour::of_icc(&icc, 1).unwrap().curves[0].clone()
    };
    let (g, a, b, c, d) = (2.4f32, 0.9479, 0.0521, 0.0774, 0.0405);
    for i in 0..=20 {
        let v = i as f32 / 20.0;
        let power = |v: f32| (a * v + b).max(0.0).powf(g);
        for (curve, want) in [
            (curv(&[]), v),
            (curv(&[2 * 256 + 128]), v.powf(2.5)),
            (
                curv(&[0, 20000, 65535]),
                match v < 0.5 {
                    true => v * 2.0 * 20000.0 / 65535.0,
                    false => (20000.0 + (v - 0.5) * 2.0 * 45535.0) / 65535.0,
                },
            ),
            (para(0, &[1.8]), v.powf(1.8)),
            (
                para(1, &[g, a, -0.2]),
                if v >= 0.2 / a {
                    (a * v - 0.2).max(0.0).powf(g)
                } else {
                    0.0
                },
            ),
            (
                para(2, &[g, a, -0.2, 0.1]),
                if v >= 0.2 / a {
                    (a * v - 0.2).max(0.0).powf(g) + 0.1
                } else {
                    0.1
                },
            ),
            (
                para(3, &[g, a, b, c, d]),
                if v >= d { power(v) } else { c * v },
            ),
            (
                para(4, &[g, a, b, c, d, 0.01, 0.02]),
                if v >= d {
                    power(v) + 0.01
                } else {
                    c * v + 0.02
                },
            ),
        ] {
            expect_that!(grey(curve).light(v), near(want, 1e-3), "{v}");
        }
    }
    // Under 0 and over 1 it goes on.
    expect_that!(grey(curv(&[2 * 256])).light(-0.5), near(-0.25, 1e-6));
    expect_that!(grey(curv(&[0, 32768, 65535])).light(1.5), near(1.5, 1e-3));

    let place = |v: [f32; 3]| [&b"XYZ \0\0\0\0"[..], &v.map(fixed).concat()].concat();
    let m = color::mul(
        &color::adapt(color::D65, [0.9642, 1.0, 0.8249]),
        &color::xyz_from_rgb(color::DISPLAY_P3, color::D65),
    );
    let column = |i: usize| place([m[0][i], m[1][i], m[2][i]]);
    let curve = para(3, &[2.4, 1.0 / 1.055, 0.055 / 1.055, 1.0 / 12.92, 0.04045]);
    let mut tags = vec![
        (b"rXYZ", column(0)),
        (b"gXYZ", column(1)),
        (b"bXYZ", column(2)),
    ];
    tags.extend([
        (b"rTRC", curve.clone()),
        (b"gTRC", curve.clone()),
        (b"bTRC", curve),
    ]);
    let icc = profile(b"RGB ", &tags);
    let colour = Colour::of_icc(&icc, 3).unwrap();
    let want = color::inverse(&color::p3_from_srgb()).unwrap();
    let got = colour.to_srgb.unwrap();
    expect_that!(apart(got.as_flattened(), want.as_flattened()), lt(1e-3));
    // Of the wrong kind it says nothing, without curves it cannot be used, and cut short it is damaged.
    expect_that!(Colour::of_icc(&icc, 1).unwrap(), eq(&Colour::srgb()));
    expect_that!(Colour::of_icc(&profile(b"RGB ", &[]), 3), err(anything()));
    for end in 0..icc.len() {
        let _ = Colour::of_icc(&icc[..end], 3);
    }
}

/// Written by `tifffile` and `libjxl`: big-endian 16-bit LZW with a predictor, and 8-bit without loss.
#[gtest]
fn other_programs_files_are_read() {
    let value = |i: usize| (i * 611 % 65536) as u16;
    let lzw = bytes(
        "4d4d002a00000008000e0100000400000001000000070101000400000001000000050102000300000003000000b6\
         0103000300000001000500000106000300000001000200000111000400000001000000d001150003000000010003\
         0000011600040000000100000005011700040000000100000044011a000500000001000000bc011b000500000001\
         000000c4011c00030000000100010000012800030000000100010000013d00030000000100020000000000000010\
         001000100000000100000001000000010000000100000000800000002318118c0714c2215098642e1d0d8843c641\
         f1a2086ce587c66231b8d420c83e33284d2048ec724d254b17530c04d88e4b2f93c41907c6537d9a42984e663010",
    );
    let raw = crate::decode(&lzw).unwrap();
    assert_that!((raw.width, raw.height), eq((7, 5)));
    let want: Vec<f32> = (0..105)
        .map(|i| color::srgb_decode(f32::from(value(i)) / 65535.0))
        .collect();
    expect_that!(apart(&light(&raw), &want), lt(1e-6));
    for end in 0..lzw.len() {
        let _ = crate::decode(&lzw[..end]);
    }
    let jxl = bytes(
        "ff0a20401009080001000c014b18938e834380c9248470541888c1d278b0628c88888ec197c2bd408c000ee09e13\
         dfc1c2d2ab184c0fc3fa63784c64b73eb9a94eecfa4d765cdfc0963ef5ee253009",
    );
    let told = inspect(&jxl).unwrap();
    expect_that!(told.format, eq(Format::Jxl));
    if cfg!(feature = "jxl") {
        expect_that!(
            (told.size, told.source),
            eq((Some((7, 5)), Some(Source::Rendered)))
        );
        let raw = crate::decode(&jxl).unwrap();
        let want: Vec<f32> = (0..105)
            .map(|i| color::srgb_decode(f32::from(value(i) >> 8) / 255.0))
            .collect();
        expect_that!(apart(&light(&raw), &want), lt(1e-5));
        for end in (0..jxl.len()).step_by(3) {
            let _ = crate::decode(&jxl[..end]);
        }
    } else {
        expect_that!(
            crate::decode(&jxl),
            err(matches_pattern!(Error::Unsupported(_)))
        );
    }
}

/// A Leaf back's samples look like a grey picture, and only its own data says that they are not.
#[gtest]
fn a_leaf_backs_samples_are_no_picture() {
    let file = |last: u16| {
        let mut file = b"II*\0\x08\0\0\0\x08\0".to_vec();
        for (tag, value) in [
            (256, 4),
            (257, 4),
            (258, 8),
            (259, 1),
            (262, 1),
            (273, 110),
            (279, 16),
            (last, 0),
        ] {
            file.extend(u16::to_le_bytes(tag));
            file.extend([4, 0, 1, 0, 0, 0]);
            file.extend(u32::to_le_bytes(value));
        }
        file.extend([9; 20]);
        file
    };
    expect_true!(is_finished_tiff(&file(50000)));
    expect_false!(is_finished_tiff(&file(crate::camera::leaf::LEAF_DATA)));
}

/// Pictures too large for the caller are refused by their headers.
#[gtest]
fn a_limit_is_kept() {
    let (png, _) = png_file(2, 8, false, 23, 17, &[]);
    for (most, fits) in [(23 * 17, true), (23 * 17 - 1, false)] {
        expect_that!(crate::decode_within(&png, most).is_ok(), eq(fits));
    }
    let refused = crate::decode_within(&png, 10);
    expect_that!(refused, err(matches_pattern!(Error::TooLarge(_))));
    // A side is no longer than a header's 32 bits say, however many pixels are allowed.
    let most = u32::MAX as usize;
    for (w, h, fits) in [
        (most, 1, true),
        (1, most, true),
        (most + 1, 1, false),
        (1, most + 1, false),
        (0, 1, false),
        (1, 0, false),
    ] {
        expect_eq!(check_size("PNG", w, h, usize::MAX).is_ok(), fits, "{w}x{h}");
    }
}

/// What this crate writes comes back as it was, with its EXIF and its XMP.
#[cfg(all(
    feature = "export",
    feature = "edit",
    feature = "jxl",
    feature = "metadata"
))]
#[gtest]
fn exports_open_again() {
    use crate::edit::{Control, DevelopParams, Editor, View};
    use crate::export::{Codec, Export, Picture};
    use crate::{ColorSpace, Rgb16};
    let pixels = (0..64 * 48 * 3u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 16) as u16);
    let picture = Rgb16 {
        width: 64,
        height: 48,
        pixels: pixels.collect(),
    };
    for codec in [
        Codec::Png,
        Codec::Tiff { compress: true },
        Codec::Tiff { compress: false },
        Codec::JpegXl,
    ] {
        for space in [
            ColorSpace::Srgb,
            ColorSpace::DisplayP3,
            ColorSpace::AdobeRgb,
        ] {
            let file = Export::new(codec)
                .encode(&Picture::rgb16(&picture, space))
                .unwrap();
            let raw = crate::decode(&file).unwrap();
            assert_that!(raw.source, eq(Source::Rendered));
            // Rendered into the space it was written in, it is the same picture again.
            let editor = Editor::new(&raw);
            let view = View::full().space(space);
            let back = editor.render_rgb16(&DevelopParams::default(), &view, &Control::default());
            let back = back.unwrap();
            // By light: near black a power curve has hundreds of codes to nothing.
            let light = |p: &Rgb16| -> Vec<f32> {
                p.pixels
                    .iter()
                    .map(|&v| (f32::from(v) / 65535.0).powf(2.2))
                    .collect()
            };
            let off = apart(&light(&back), &light(&picture));
            expect_that!(off, lt(5e-4), "{codec:?} {space:?}");
        }
    }
    // And with what is said of it.
    let mut about = crate::metadata::Metadata::default();
    about.shot.make = Some("Acme".into());
    let mut said = crate::metadata::Editorial::default();
    said.set(crate::metadata::Field::City, "Oslo");
    about.editorial = said.clone();
    for codec in [Codec::Png, Codec::Tiff { compress: true }, Codec::JpegXl] {
        let export = Export::new(codec).metadata(&about);
        let file = export.encode(&Picture::rgb16(&picture, ColorSpace::Srgb));
        let file = file.unwrap();
        let raw = crate::decode(&file).unwrap();
        expect_eq!(raw.shot.make.as_deref(), Some("Acme"), "{codec:?}");
        let read = crate::metadata::read(&file).unwrap();
        expect_eq!(read.editorial, said, "{codec:?}");
    }
    let file = Export::new(Codec::Png).encode(&Picture::rgb16(&picture, ColorSpace::AdobeRgb));
    let read = crate::metadata::read(&file.unwrap()).unwrap();
    expect_true!(read.icc.is_some());
}

/// How a TIFF's samples are laid out.
#[derive(Clone, Copy, Debug)]
struct Laid {
    /// Samples to a pixel, and what they are: 0 grey whose white is 0, 1 grey, 2 colour.
    per: usize,
    kind: u32,
    /// Bits of a sample; 32 are floats.
    bits: usize,
    tiled: bool,
    planar: bool,
    predicted: bool,
    big: bool,
}

/// Sample `c` of the pixel at (`x`, `y`), of 65535.
fn sample(x: usize, y: usize, c: usize) -> usize {
    (x * 1801 + y * 977 + c * 20011) % 65536
}

/// A TIFF without compression of 37 x 21 pixels, in tiles of 16 or in strips of 8 rows, that names camera `make`.
fn tiff_of(laid: Laid, make: Option<&str>) -> Vec<u8> {
    let (w, h) = (37usize, 21usize);
    let (tw, th) = if laid.tiled { (16, 16) } else { (w, 8) };
    let (planes, own) = match laid.planar {
        true => (laid.per, 1),
        false => (1, laid.per),
    };
    let order = |bytes: &[u8]| -> Vec<u8> {
        match laid.big {
            true => bytes.iter().rev().copied().collect(),
            false => bytes.to_vec(),
        }
    };
    let mut parts = Vec::new();
    for plane in 0..planes {
        for (top, left) in (0..h)
            .step_by(th)
            .flat_map(|y| (0..w).step_by(tw).map(move |x| (y, x)))
        {
            let mut part = Vec::new();
            // The last strip has no rows below the picture; a tile has, and columns beside it.
            let rows = if laid.tiled { th } else { th.min(h - top) };
            for y in top..top + rows {
                let mut before = vec![0; own];
                for i in 0..tw * own {
                    let v = sample(left + i / own, y, plane + i % own);
                    if laid.bits == 32 {
                        part.extend(order(&(v as f32 / 65535.0).to_le_bytes()));
                        continue;
                    }
                    let v = if laid.bits == 8 { v >> 8 } else { v };
                    let less = if laid.predicted { before[i % own] } else { 0 };
                    before[i % own] = v;
                    let v = (v.wrapping_sub(less) as u16).to_le_bytes();
                    part.extend(order(&v[..laid.bits / 8]));
                }
            }
            parts.push(part);
        }
    }
    let (places, sizes) = if laid.tiled { (324, 325) } else { (273, 279) };
    let float = if laid.bits == 32 { 3 } else { 1 };
    let mut tags = vec![
        (256, vec![w]),
        (257, vec![h]),
        (258, vec![laid.bits; laid.per]),
        (259, vec![1]),
        (262, vec![laid.kind as usize]),
        (places, vec![0; parts.len()]),
        (277, vec![laid.per]),
        (sizes, parts.iter().map(Vec::len).collect()),
        (284, vec![1 + usize::from(laid.planar)]),
        (317, vec![1 + usize::from(laid.predicted)]),
        (339, vec![float; laid.per]),
    ];
    match laid.tiled {
        true => tags.extend([(322, vec![tw]), (323, vec![th])]),
        false => tags.push((278, vec![th])),
    }
    if let Some(make) = make {
        tags.push((271, make.bytes().map(usize::from).chain([0]).collect()));
    }
    tags.sort();
    let long = |v: usize| order(&(v as u32).to_le_bytes());
    let short = |v: usize| order(&(v as u16).to_le_bytes());
    let mut file = if laid.big {
        b"MM".to_vec()
    } else {
        b"II".to_vec()
    };
    file.extend([short(42), long(8), short(tags.len())].concat());
    let mut beyond = 8 + 2 + tags.len() * 12 + 4;
    let mut start = beyond;
    let size = |(tag, all): &(u16, Vec<usize>)| all.len() * if *tag == 271 { 1 } else { 4 };
    start += tags.iter().map(size).filter(|&n| n > 4).sum::<usize>();
    let mut after = Vec::new();
    for (tag, all) in &mut tags {
        if *tag == places {
            for (place, part) in all.iter_mut().zip(&parts) {
                *place = start;
                start += part.len();
            }
        }
        let text = *tag == 271;
        let bytes: Vec<u8> = match text {
            true => all.iter().map(|&v| v as u8).collect(),
            false => all.iter().flat_map(|&v| long(v)).collect(),
        };
        let kind = if text { 2 } else { 4 };
        file.extend([short(usize::from(*tag)), short(kind), long(all.len())].concat());
        if bytes.len() > 4 {
            file.extend(long(beyond));
            beyond += bytes.len();
            after.extend(bytes);
        } else {
            file.extend(&bytes);
            file.resize(file.len() + 4 - bytes.len(), 0);
        }
    }
    file.extend(long(0));
    file.extend(after);
    parts.iter().for_each(|part| file.extend(part));
    file
}

/// However its samples are laid out, a TIFF is the same picture; floats without a profile are light.
#[rstest]
fn every_tiff_is_read(
    #[values((1, 0), (1, 1), (3, 2), (4, 2))] (per, kind): (usize, u32),
    #[values(8, 16, 32)] bits: usize,
    #[values(false, true)] tiled: bool,
    #[values(false, true)] planar: bool,
    #[values(false, true)] predicted: bool,
    #[values(false, true)] big: bool,
) {
    if bits == 32 && (predicted || kind == 0) {
        return;
    }
    let laid = Laid {
        per,
        kind,
        bits,
        tiled,
        planar,
        predicted,
        big,
    };
    let raw = crate::decode(&tiff_of(laid, None)).unwrap();
    assert_that!((raw.width, raw.height), eq((37, 21)));
    let want: Vec<f32> = (0..37 * 21 * 3)
        .map(|i| {
            // A fourth channel is no colour.
            let v = sample(i / 3 % 37, i / 3 / 37, if per == 1 { 0 } else { i % 3 });
            let v = match bits {
                8 => (v >> 8) as f32 / 255.0,
                _ => v as f32 / 65535.0,
            };
            let v = if kind == 0 { 1.0 - v } else { v };
            if bits == 32 { v } else { color::srgb_decode(v) }
        })
        .collect();
    assert_that!(apart(&light(&raw), &want), lt(1e-5));
}

/// The small picture in a camera's file that cannot be read is not taken for the photo.
#[gtest]
fn a_cameras_thumbnail_is_not_its_photo() {
    let laid = Laid {
        per: 3,
        kind: 2,
        bits: 8,
        tiled: false,
        planar: false,
        predicted: false,
        big: false,
    };
    let of = |make: Option<&str>, more: usize| {
        let mut file = tiff_of(laid, make);
        file.resize(file.len() + more, 7);
        is_finished_tiff(&file)
    };
    expect_true!(of(None, 0) && of(None, 50_000));
    expect_true!(of(Some("Acme"), 0));
    expect_false!(of(Some("Acme"), 50_000));
    // A second page is none of a camera's, unless it is larger or a sensor's samples.
    let paged = |width: u32, kind: u32| {
        let mut file = tiff_of(laid, None);
        let next = 10 + 12 * usize::from(u16::from_le_bytes([file[8], file[9]]));
        let at = file.len() as u32;
        file[next..next + 4].copy_from_slice(&at.to_le_bytes());
        file.extend(3u16.to_le_bytes());
        for (tag, value) in [(256u16, width), (257, 8), (262, kind)] {
            file.extend(tag.to_le_bytes());
            file.extend(4u16.to_le_bytes());
            file.extend([1, value].map(u32::to_le_bytes).as_flattened());
        }
        file.extend([0; 4]);
        is_finished_tiff(&file)
    };
    expect_true!(paged(8, 2));
    expect_false!(paged(8000, 2));
    expect_false!(paged(8, 32803));
}
