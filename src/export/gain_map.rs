//! Gain maps: a second, smaller JPEG after an ordinary one, which says how much brighter each place
//! is on an HDR display. As ISO 21496-1 has it, and Google's Ultra HDR 1.0 for older readers, the
//! second picture found by CIPA DC-007's directory (MPF) and by Google's in XMP.

use super::{Data, Upright};
use crate::develop::color::{self, held};
use crate::develop::hdr;
use crate::jpeg_file;
use crate::metadata::Value;
use crate::tiff::write::{self, Directory};
use crate::{ColorSpace, Error, Result};
use jpeg_encoder::{ColorType, Encoder, EncodingError};
use rayon::prelude::*;
use std::borrow::Cow;

/// Pixels of the picture, each way, to one of the map.
const STEP: usize = 2;
/// Added to both lights, so that the gain of black is not without end.
const OFFSET: f32 = 1.0 / 64.0;
const ISO: &[u8] = b"urn:iso:std:iso:ts:21496:-1\0";
const MPF: &[u8] = b"MPF\0";
/// The least and the newest version of ISO 21496-1 a reader must know.
const VERSION: [u8; 4] = [0; 4];

/// The picture as an HDR display shows it, upright.
pub(super) struct Hdr<'a> {
    pub width: usize,
    pub height: usize,
    pub pixels: Cow<'a, [f32]>,
    pub space: ColorSpace,
}

/// A gain map as a JPEG.
pub(super) struct GainMap(Vec<u8>);

impl GainMap {
    pub fn new(sdr: &Upright, bright: &Hdr, quality: u8) -> Result<Self> {
        let (Some(space), Data::Eight(all)) = (sdr.space, &sdr.data) else {
            return Err(Error::Unsupported(
                "a gain map goes with 8 bits of a colour space, not a device's".into(),
            ));
        };
        if (bright.width, bright.height) != (sdr.width, sdr.height) {
            return Err(Error::Inconsistent(format!(
                "the HDR picture is {}x{} and the other {}x{}",
                bright.width, bright.height, sdr.width, sdr.height
            )));
        }
        let back = color::inverse(&bright.space.srgb_to()).unwrap_or(color::IDENTITY);
        let to_base = color::mul(&space.srgb_to(), &back);
        let light: Vec<f32> = (0..=u8::MAX)
            .map(|v| space.decode(f32::from(v) / 255.0))
            .collect();
        let (width, height) = (sdr.width.div_ceil(STEP), sdr.height.div_ceil(STEP));
        // Each place's gain in stops, and its brightest part.
        let mut gains = vec![([0.0f32; 3], 0.0f32); width * height];
        let rows = gains.par_chunks_mut(width).enumerate();
        rows.for_each(|(y, row)| {
            for (x, (gain, most)) in row.iter_mut().enumerate() {
                let (mut old, mut new, mut count) = ([0.0; 3], [0.0; 3], 0.0);
                for y in y * STEP..((y + 1) * STEP).min(sdr.height) {
                    for x in x * STEP..((x + 1) * STEP).min(sdr.width) {
                        let at = (y * sdr.width + x) * 3;
                        for c in 0..3 {
                            old[c] += light[usize::from(all[at + c])];
                            new[c] += held(bright.pixels[at + c], -1e6, 1e6);
                        }
                        count += 1.0;
                    }
                }
                let new = color::apply(&to_base, new.map(|v| v / count));
                let new = new.map(|v| held(v, 0.0, hdr::PQ_PEAK / hdr::WHITE));
                *most = new.into_iter().fold(0.0, f32::max);
                let stops = |c: usize| ((new[c] + OFFSET) / (old[c] / count + OFFSET)).log2();
                *gain = [0, 1, 2].map(stops);
            }
        });
        // One range for the three colours: older readers take no more than one from XMP.
        let all = || gains.iter().flat_map(|(gain, _)| *gain);
        let least = all().reduce(f32::min).unwrap_or_default();
        // A range of nothing is one no reader can divide by.
        let most = all().fold(least + 1.0 / 256.0, f32::max);
        let peak = gains.iter().map(|(_, most)| *most).fold(1.0, f32::max);
        // The whole map is for a display that shows its brightest place, or one a little brighter
        // than white where nothing is.
        let headroom = peak.log2().max(1.0 / 16.0);
        let level = |v: f32| (held((v - least) / (most - least), 0.0, 1.0) * 255.0 + 0.5) as u8;
        let pixels: Vec<u8> = all().map(level).collect();

        let mut out = Vec::new();
        let mut encoder = Encoder::new(&mut out, quality);
        let size = [width, height].map(|v| v as u16);
        let packet = [jpeg_file::XMP, xmp(least, most, headroom).as_bytes()].concat();
        encoder.add_app_segment(1, packet).map_err(failed)?;
        encoder
            .add_app_segment(2, iso(least, most, headroom))
            .map_err(failed)?;
        let done = encoder.encode(&pixels, size[0], size[1], ColorType::Rgb);
        done.map_err(failed)?;
        Ok(Self(out))
    }

    /// What the first picture's XMP says of the second: a description of its own.
    pub fn in_xmp(&self) -> String {
        format!(
            r#"<rdf:Description rdf:about="" xmlns:Container="http://ns.google.com/photos/1.0/container/" xmlns:Item="http://ns.google.com/photos/1.0/container/item/" xmlns:hdrgm="http://ns.adobe.com/hdr-gain-map/1.0/" hdrgm:Version="1.0"><Container:Directory><rdf:Seq><rdf:li rdf:parseType="Resource"><Container:Item Item:Semantic="Primary" Item:Mime="image/jpeg"/></rdf:li><rdf:li rdf:parseType="Resource"><Container:Item Item:Semantic="GainMap" Item:Mime="image/jpeg" Item:Length="{}"/></rdf:li></rdf:Seq></Container:Directory></rdf:Description>"#,
            self.0.len()
        )
    }

    /// The first picture's APP2 segments that say there is a second.
    pub fn segments() -> Result<[Vec<u8>; 2]> {
        let mut pictures = Directory::default();
        pictures.set(0xB000, Value::Undefined(b"0100".to_vec()));
        pictures.long(0xB001, &[2])?;
        let mut entries = vec![0; 32];
        // A baseline picture, and the one to show; the second is of no kind MPF has.
        entries[..4].copy_from_slice(&0x2003_0000u32.to_le_bytes());
        pictures.set(0xB002, Value::Undefined(entries));
        Ok([
            [ISO, &VERSION].concat(),
            [MPF, &write::file(&[pictures])?].concat(),
        ])
    }

    /// Puts the map after `jpeg`, and in its directory where that is.
    pub fn follow(&self, jpeg: &mut Vec<u8>) -> Result<()> {
        let segments = jpeg_file::segments(jpeg);
        let is_directory = |s: &&crate::jpeg_segments::Segment| {
            s.marker == jpeg_file::APP2 && jpeg[s.start..s.end].starts_with(MPF)
        };
        let place = segments.iter().find(is_directory);
        let place = place.ok_or("JPEG has no directory of pictures")?;
        // Places are counted from the directory's own start; the entries are the last of it.
        let (from, entries) = (place.start + MPF.len(), place.end - 32);
        for (at, value) in [
            (entries + 4, jpeg.len()),
            (entries + 16 + 4, self.0.len()),
            (entries + 16 + 8, jpeg.len() - from),
        ] {
            let value = u32::try_from(value)
                .map_err(|_| Error::TooLarge("JPEG would pass 4 GiB".into()))?;
            jpeg[at..at + 4].copy_from_slice(&value.to_le_bytes());
        }
        jpeg.extend_from_slice(&self.0);
        Ok(())
    }
}

fn failed(e: EncodingError) -> Error {
    Error::Unsupported(format!("JPEG: {e}"))
}

/// How to undo the map, as ISO 21496-1's annex C has it: fractions, high byte first.
fn iso(least: f32, most: f32, headroom: f32) -> Vec<u8> {
    const BELOW: u32 = 1 << 16;
    let mut out = [ISO, &VERSION].concat();
    // Three gains to a pixel, for the primaries of the first picture.
    out.push(0b1100_0000);
    let mut add = |v: f32| {
        // Signed ones and others are alike, as those others are not below 0.
        out.extend(((v * BELOW as f32).round() as i32).to_be_bytes());
        out.extend(BELOW.to_be_bytes());
    };
    // The first picture's headroom, then the other's.
    add(0.0);
    add(headroom);
    for _ in 0..3 {
        // The power the map is encoded with is 1.
        for v in [least, most, 1.0, OFFSET, OFFSET] {
            add(v);
        }
    }
    out
}

/// [`iso`] as Ultra HDR 1.0 has it, in XMP.
fn xmp(least: f32, most: f32, headroom: f32) -> String {
    format!(
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:hdrgm="http://ns.adobe.com/hdr-gain-map/1.0/" hdrgm:Version="1.0" hdrgm:GainMapMin="{least:.6}" hdrgm:GainMapMax="{most:.6}" hdrgm:Gamma="1.0" hdrgm:OffsetSDR="{OFFSET}" hdrgm:OffsetHDR="{OFFSET}" hdrgm:HDRCapacityMin="0.0" hdrgm:HDRCapacityMax="{headroom:.6}" hdrgm:BaseRenditionIsHDR="False"/></rdf:RDF></x:xmpmeta>"#
    )
}
