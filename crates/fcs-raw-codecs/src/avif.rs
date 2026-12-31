//! AVIF: AV1 by rav1e, in a container of this crate's own that has room for a profile, EXIF and XMP.

use fcs_raw::export::{Chroma, Parts, Samples};
use fcs_raw::{ColorSpace, Error, Result};
use rav1e::prelude::*;
use rayon::prelude::*;

/// What stands for a profile's own colours in CICP: not specified.
const OWN: u8 = 2;

pub(super) fn encode(parts: &Parts, quality: u8, bits: u8, speed: u8) -> Result<Vec<u8>> {
    if !matches!(bits, 10 | 12) || speed > 10 {
        return Err(Error::Inconsistent(format!(
            "AVIF of {bits} bits at a speed of {speed}"
        )));
    }
    let (w, h) = parts.size();
    if w > 65_535 || h > 65_535 {
        return Err(Error::TooLarge(
            "AVIF has at most 65,535 pixels to a side".into(),
        ));
    }
    let named = parts.space().and_then(ColorSpace::cicp);
    if named.is_none() && parts.icc().is_none() {
        return Err(Error::Unsupported(
            "AVIF names these colours by their profile alone, which is left out".into(),
        ));
    }
    let (primaries, curve) = named.unwrap_or((OWN, OWN));
    // How brightness is made of red and blue: BT.2020's way for its primaries, and else BT.601's, which
    // is what a program takes that is not told.
    let (matrix, red, blue) = match primaries {
        9 => (9, 0.2627, 0.0593),
        _ => (6, 0.299, 0.114),
    };
    let sampling = match (parts.channels(), parts.chroma()) {
        (1, _) => ChromaSampling::Cs400,
        (_, Some(Chroma::Full)) => ChromaSampling::Cs444,
        (_, Some(Chroma::HalfWidth)) => ChromaSampling::Cs422,
        (_, None) if quality >= 90 => ChromaSampling::Cs444,
        _ => ChromaSampling::Cs420,
    };
    let planes = planes(parts, bits, sampling, (red, blue));

    let failed = |e: &dyn std::fmt::Debug| Error::Unsupported(format!("AVIF: {e:?}"));
    // As much lost as by a JPEG of that quality: measured in docs/EXPORT.md.
    let quality = f32::from(quality);
    let quantizer = match quality {
        80.0.. => (100.0 - quality) * 6.6,
        _ => 132.0 + (80.0 - quality) * 1.5,
    };
    let mut speed_settings = SpeedSettings::from_preset(speed);
    // For what comes before and after a frame, which a photo has not.
    speed_settings.multiref = false;
    speed_settings.rdo_lookahead_frames = 1;
    speed_settings.scene_detection_mode = SceneDetectionSpeed::None;
    let brightness = parts.brightness();
    let light = brightness.map(|(most, mean)| [most, mean].map(|v| v.round().min(65_535.0) as u16));
    let config = EncoderConfig {
        width: w,
        height: h,
        bit_depth: bits.into(),
        chroma_sampling: sampling,
        chroma_sample_position: ChromaSamplePosition::Unknown,
        pixel_range: PixelRange::Full,
        color_description: described(primaries, curve, matrix),
        content_light: light.map(|[most, mean]| ContentLight {
            max_content_light_level: most,
            max_frame_average_light_level: mean,
        }),
        still_picture: true,
        quantizer: quantizer as usize,
        min_quantizer: quantizer as u8,
        // Tiles are made side by side, and cost a little of the file's size each.
        tiles: (w * h / (256 * 256)).clamp(1, rayon::current_num_threads()),
        speed_settings,
        ..EncoderConfig::default()
    };
    let config = Config::new().with_encoder_config(config);
    let mut context: Context<u16> = config.new_context().map_err(|e| failed(&e))?;
    let mut frame = context.new_frame();
    for (plane, (samples, across)) in frame.planes.iter_mut().zip(&planes) {
        let samples: Vec<u8> = samples.iter().flat_map(|v| v.to_le_bytes()).collect();
        plane.copy_from_raw_u8(&samples, across * 2, 2);
    }
    context.send_frame(frame).map_err(|e| failed(&e))?;
    context.flush();
    let mut stream = Vec::new();
    loop {
        match context.receive_packet() {
            Ok(packet) => stream.extend(packet.data),
            Err(EncoderStatus::Encoded) => {}
            Err(EncoderStatus::LimitReached) => break,
            Err(e) => return Err(failed(&e)),
        }
    }
    let about = About {
        size: (w as u32, h as u32),
        av1c: context.container_sequence_header(),
        bits,
        colour: [primaries, curve, matrix],
        light,
    };
    file(parts, &about, &stream)
}

fn described(primaries: u8, curve: u8, matrix: u8) -> Option<ColorDescription> {
    Some(ColorDescription {
        color_primaries: match primaries {
            1 => ColorPrimaries::BT709,
            9 => ColorPrimaries::BT2020,
            12 => ColorPrimaries::SMPTE432,
            _ => ColorPrimaries::Unspecified,
        },
        transfer_characteristics: match curve {
            8 => TransferCharacteristics::Linear,
            13 => TransferCharacteristics::SRGB,
            16 => TransferCharacteristics::SMPTE2084,
            18 => TransferCharacteristics::HLG,
            _ => TransferCharacteristics::Unspecified,
        },
        matrix_coefficients: match matrix {
            9 => MatrixCoefficients::BT2020NCL,
            _ => MatrixCoefficients::BT601,
        },
    })
}

/// Brightness and two of colour, or grey, each with how many samples are in a row of it.
fn planes(
    parts: &Parts,
    bits: u8,
    sampling: ChromaSampling,
    (red, blue): (f32, f32),
) -> Vec<(Vec<u16>, usize)> {
    let (w, h) = parts.size();
    let channels = parts.channels();
    let most = f32::from((1u16 << bits) - 1);
    let middle = f32::from(1u16 << (bits - 1));
    let samples = parts.samples();
    // Of pixel `at`, 0 to `most`.
    let pixel = |at: usize| {
        let of = |c: usize| match samples {
            Samples::Eight(all) => f32::from(all[at * channels + c]) / 255.0 * most,
            Samples::Sixteen(all) => f32::from(all[at * channels + c]) / 65_535.0 * most,
            _ => 0.0,
        };
        match channels {
            1 => [of(0), 0.0, 0.0],
            _ => {
                let [r, g, b] = [0, 1, 2].map(of);
                let light = red * r + (1.0 - red - blue) * g + blue * b;
                let part = |v: f32, share: f32| (v - light) / (2.0 - 2.0 * share);
                [light, part(b, blue), part(r, red)]
            }
        }
    };
    let whole = |v: f32| (v + 0.5).clamp(0.0, most) as u16;
    let light = (0..w * h).into_par_iter().map(|at| whole(pixel(at)[0]));
    let mut planes = vec![(light.collect(), w)];
    let (across, down) = match sampling {
        ChromaSampling::Cs400 => return planes,
        ChromaSampling::Cs444 => (1, 1),
        ChromaSampling::Cs422 => (2, 1),
        ChromaSampling::Cs420 => (2, 2),
    };
    let (cw, ch) = (w.div_ceil(across), h.div_ceil(down));
    let colour: Vec<[u16; 2]> = (0..cw * ch)
        .into_par_iter()
        .map(|at| {
            let (x, y) = (at % cw * across, at / cw * down);
            let mut sum = [0.0; 2];
            for dy in 0..down {
                for dx in 0..across {
                    // The last is taken twice where the size is odd.
                    let [_, b, r] = pixel((y + dy).min(h - 1) * w + (x + dx).min(w - 1));
                    sum = [sum[0] + b, sum[1] + r];
                }
            }
            sum.map(|v| whole(v / (across * down) as f32 + middle))
        })
        .collect();
    for c in 0..2 {
        planes.push((colour.iter().map(|p| p[c]).collect(), cw));
    }
    planes
}

/// What the container says of the stream.
struct About {
    size: (u32, u32),
    av1c: Vec<u8>,
    bits: u8,
    /// Primaries, curve and matrix.
    colour: [u8; 3],
    light: Option<[u16; 2]>,
}

fn boxed(name: &[u8; 4], parts: &[&[u8]]) -> Vec<u8> {
    let size = 8 + parts.iter().map(|p| p.len()).sum::<usize>();
    let mut out = (size as u32).to_be_bytes().to_vec();
    out.extend(name);
    parts.iter().for_each(|p| out.extend_from_slice(p));
    out
}

/// A file as ISO/IEC 23008-12 (HEIF) and AVIF 1.1 have it: the picture is item 1, and EXIF and XMP
/// items that describe it.
fn file(parts: &Parts, about: &About, stream: &[u8]) -> Result<Vec<u8>> {
    // EXIF starts after as many bytes as its first four say.
    let exif = parts.exif().map(|exif| [&[0; 4], exif].concat());
    let xmp = parts.xmp().map(str::as_bytes);
    let mut items: Vec<(&[u8; 4], &[u8], &[u8])> = vec![(b"av01", b"\0", stream)];
    items.extend(exif.as_deref().map(|e| (b"Exif", &b"\0"[..], e)));
    items.extend(xmp.map(|x| (b"mime", &b"\0application/rdf+xml\0"[..], x)));
    let count = (items.len() as u16).to_be_bytes();

    let named = items.iter().zip(1u16..).map(|((kind, rest, _), id)| {
        let id = id.to_be_bytes();
        // Version 2, which has types.
        boxed(b"infe", &[&[2, 0, 0, 0], &id, &[0, 0], &kind[..], rest])
    });
    let named: Vec<u8> = named.flatten().collect();
    let describes = (2..=items.len() as u16)
        .flat_map(|id| boxed(b"cdsc", &[&id.to_be_bytes(), &[0, 1], &[0, 1]]));
    let describes: Vec<u8> = describes.collect();

    let depths: &[u8] = match parts.channels() {
        1 => &[1, about.bits],
        _ => &[3, about.bits, about.bits, about.bits],
    };
    let (w, h) = (about.size.0.to_be_bytes(), about.size.1.to_be_bytes());
    let [primaries, curve, matrix] = about.colour;
    let named_colours = [0, primaries, 0, curve, 0, matrix, 0x80];
    // Those a program must understand have the high bit set: how the stream is coded.
    let mut properties = vec![
        boxed(b"av1C", &[&about.av1c]),
        boxed(b"ispe", &[&[0; 4], &w, &h]),
        boxed(b"pixi", &[&[0; 4], depths]),
        boxed(b"colr", &[b"nclx", &named_colours]),
    ];
    properties.extend(parts.icc().map(|icc| boxed(b"colr", &[b"prof", icc])));
    properties.extend(
        about
            .light
            .map(|[most, mean]| boxed(b"clli", &[&most.to_be_bytes(), &mean.to_be_bytes()])),
    );
    let used: Vec<u8> = (1..=properties.len() as u8)
        .map(|i| if i == 1 { 0x81 } else { i })
        .collect();
    let owned = [
        &[0; 4][..],
        &[0, 0, 0, 1],
        &[0, 1],
        &[used.len() as u8],
        &used,
    ]
    .concat();

    let start = boxed(b"ftyp", &[b"avif\0\0\0\0", b"avifmif1miaf"]);
    let meta = |places: &[u8]| {
        let references = match describes.is_empty() {
            true => Vec::new(),
            false => boxed(b"iref", &[&[0; 4], &describes]),
        };
        boxed(
            b"meta",
            &[
                &[0; 4],
                &boxed(b"hdlr", &[&[0; 8], b"pict", &[0; 13]]),
                &boxed(b"pitm", &[&[0; 4], &[0, 1]]),
                // Places and lengths of four bytes each.
                &boxed(b"iloc", &[&[0; 4], &[0x44, 0], &count, places]),
                &boxed(b"iinf", &[&[0; 4], &count, &named]),
                &references,
                &boxed(
                    b"iprp",
                    &[
                        &boxed(b"ipco", &[&properties.concat()]),
                        &boxed(b"ipma", &[&owned]),
                    ],
                ),
            ],
        )
    };
    let places = |from: usize| {
        let mut at = from;
        let mut out = Vec::new();
        for ((.., data), id) in items.iter().zip(1u16..) {
            out.extend(id.to_be_bytes());
            // In this file, in one piece.
            out.extend([0, 0, 0, 1]);
            out.extend((at as u32).to_be_bytes());
            out.extend((data.len() as u32).to_be_bytes());
            at += data.len();
        }
        (out, at)
    };
    // As long whatever it says of places.
    let before = start.len() + meta(&places(0).0).len() + 8;
    let (placed, end) = places(before);
    if u32::try_from(end).is_err() {
        return Err(Error::TooLarge("AVIF of more than 4 GiB".into()));
    }
    let data: Vec<&[u8]> = items.iter().map(|(.., data)| *data).collect();
    Ok([start, meta(&placed), boxed(b"mdat", &data)].concat())
}
