//! Changed copies of PNG and JPEG XL files: they are rows of parts, and all but those that say what
//! is said of the picture are taken along as they are.

use super::credentials;
use super::revise::Revision;
use super::update::{Altered, Patch, Redact, changed, redact_tiff, revise, sync, unsafe_to};
use super::xmp::Xmp;
use crate::Result;
use crate::camera::canon::cr3::boxes;
use crate::raster;

/// A TIFF with nothing in it, for EXIF to be put in.
pub(super) const EMPTY: &[u8] = b"II*\0\x08\0\0\0\0\0\0\0\0\0";

/// EXIF and an XMP packet as they are to be, from what they were; `None` for none.
type Said = (Option<Vec<u8>>, Option<String>);

fn said(
    exif: Option<&[u8]>,
    old: Option<&[u8]>,
    change: impl FnOnce(&mut Xmp) -> Result<()>,
    redact: Redact,
    revision: &Revision,
) -> Result<Said> {
    let old = old.filter(|p| p.iter().any(|&b| b != 0 && b != b' '));
    let (xmp, altered) = changed(old, &[], change, redact, revision)?;
    let packet = (old.is_some() || !xmp.properties.is_empty()).then(|| xmp.to_packet());
    Ok((
        exif_as(exif, &altered, redact, revision)?,
        packet.transpose()?,
    ))
}

/// The EXIF block `exif`, or a new one where something is to be put in it, with what has changed.
pub(super) fn exif_as(
    exif: Option<&[u8]>,
    altered: &Altered,
    redact: Redact,
    revision: &Revision,
) -> Result<Option<Vec<u8>>> {
    let Some(exif) = exif.or(revision.adds_tags().then_some(EMPTY)) else {
        return Ok(None);
    };
    if altered.is_empty() && !redact.any() && revision.is_empty() {
        return Ok(Some(exif.to_vec()));
    }
    let mut patch = Patch::new(exif)?;
    revise(&mut patch, revision)?;
    if redact.any() {
        redact_tiff(&mut patch, redact, false)?;
    }
    sync(&mut patch, altered)?;
    Ok(Some(patch.bytes))
}

/// The chunks that are the picture, its frames, and what its colours and pixels are.
const PICTURE: [&[u8; 4]; 19] = [
    b"IHDR", b"PLTE", b"IDAT", b"IEND", b"tRNS", b"gAMA", b"cHRM", b"sRGB", b"iCCP", b"cICP",
    b"mDCV", b"cLLI", b"sBIT", b"bKGD", b"hIST", b"pHYs", b"acTL", b"fcTL", b"fdAT",
];

pub(super) fn png(
    bytes: &[u8],
    change: impl FnOnce(&mut Xmp) -> Result<()>,
    redact: Redact,
    revision: &Revision,
) -> Result<Vec<u8>> {
    let all: Vec<_> = raster::chunks(bytes).collect();
    let ends = all.last().is_some_and(|(_, name, _)| name == b"IEND");
    if !ends || all.first().is_none_or(|(_, name, _)| name != b"IHDR") {
        // What is after the end of one is not read as chunks.
        return Err(unsafe_to("PNG is cut short"));
    }
    let old = raster::xmp(bytes);
    let is_xmp = |name: &[u8; 4], body: &[u8]| name == b"iTXt" && body.starts_with(raster::PNG_XMP);
    let packed = all.iter().any(|(_, name, body)| is_xmp(name, body));
    if packed && old.is_none() && !redact.any() {
        return Err(unsafe_to("the PNG's XMP does not read"));
    }
    let exif = all.iter().find(|(_, name, _)| name == b"eXIf");
    let exif = exif.map(|(_, _, body)| *body);
    let (exif, packet) = said(exif, old.as_deref(), change, redact, revision)?;
    let mut out = bytes[..8].to_vec();
    for (start, name, body) in &all {
        let old = is_xmp(name, body) || name == b"eXIf";
        let signed = revision.unsigned && name == credentials::CHUNK;
        let secret = redact.any() && !PICTURE.contains(&name);
        if !(old || signed || secret) {
            out.extend(&bytes[*start..start + 12 + body.len()]);
        }
        if name == b"IHDR" {
            if let Some(exif) = &exif {
                raster::chunk(&mut out, b"eXIf", &[exif])?;
            }
            if let Some(packet) = &packet {
                // Not packed, and in no language.
                let head = [raster::PNG_XMP, &[0; 4]].concat();
                raster::chunk(&mut out, b"iTXt", &[&head, packet.as_bytes()])?;
            }
        }
    }
    let (at, _, body) = all[all.len() - 1];
    if !redact.any() {
        out.extend(&bytes[at + 12 + body.len()..]);
    }
    Ok(out)
}

fn boxed(out: &mut Vec<u8>, name: &[u8; 4], parts: &[&[u8]]) {
    let len: usize = parts.iter().map(|p| p.len()).sum();
    match u32::try_from(len + 8) {
        Ok(size) => {
            out.extend(size.to_be_bytes());
            out.extend(name);
        }
        Err(_) => {
            out.extend(1u32.to_be_bytes());
            out.extend(name);
            out.extend((len as u64 + 16).to_be_bytes());
        }
    }
    parts.iter().for_each(|p| out.extend(*p));
}

/// The boxes that are a JPEG XL's picture, its frames' places and what it takes to show it.
const STREAM: [&[u8; 4]; 7] = [
    b"JXL ", b"ftyp", b"jxll", b"jxlc", b"jxlp", b"jxli", b"jhgm",
];

pub(super) fn jxl(
    bytes: &[u8],
    change: impl FnOnce(&mut Xmp) -> Result<()>,
    redact: Redact,
    revision: &Revision,
) -> Result<Vec<u8>> {
    // The stream alone has no room for anything else: it is put in a file that has.
    let alone = bytes.starts_with(&[0xFF, 0x0A]);
    let all: Vec<([u8; 4], &[u8])> = match alone {
        true => vec![
            (*b"JXL ", b"\r\n\x87\n"),
            (*b"ftyp", b"jxl \0\0\0\0jxl "),
            (*b"jxlc", bytes),
        ],
        false => boxes(bytes).collect(),
    };
    let end = all.last().map_or(0, |(_, held)| {
        held.as_ptr() as usize - bytes.as_ptr() as usize + held.len()
    });
    if !alone && end != bytes.len() {
        return Err(unsafe_to("JPEG XL's boxes do not read"));
    }
    if !all
        .iter()
        .any(|(name, _)| name == b"jxlc" || name == b"jxlp")
    {
        return Err(unsafe_to("JPEG XL has no picture"));
    }
    // Brotli's, which this crate does not read.
    let is_packed =
        |name: &[u8; 4], held: &[u8], what: &[u8]| name == b"brob" && held.starts_with(what);
    let hidden = |(name, held): &([u8; 4], &[u8])| {
        is_packed(name, held, b"Exif") || is_packed(name, held, b"xml ")
    };
    if !redact.any() && all.iter().any(hidden) {
        return Err(unsafe_to("JPEG XL's metadata is compressed"));
    }
    let find = |what: &[u8; 4]| all.iter().find(|(n, _)| n == what).map(|(_, held)| *held);
    let old_exif = find(b"Exif").map(|held| {
        let tiff = held.split_first_chunk::<4>();
        let tiff = tiff.and_then(|(skip, rest)| rest.get(u32::from_be_bytes(*skip) as usize..));
        tiff.ok_or_else(|| unsafe_to("JPEG XL's EXIF does not read"))
    });
    let old_exif = old_exif.transpose()?;
    let (exif, packet) = said(old_exif, find(b"xml "), change, redact, revision)?;
    let same = exif.as_deref() == old_exif && packet.as_deref().map(str::as_bytes) == find(b"xml ");
    let mut out = Vec::with_capacity(bytes.len() + 4096);
    let mut told = false;
    for (name, held) in &all {
        if !told && matches!(name, b"jxlc" | b"jxlp") {
            told = true;
            if let Some(exif) = &exif {
                boxed(&mut out, b"Exif", &[&[0; 4], exif]);
            }
            if let Some(packet) = &packet {
                boxed(&mut out, b"xml ", &[packet.as_bytes()]);
            }
        }
        let old = matches!(name, b"Exif" | b"xml ");
        // What puts the JPEG together again that this was made of, metadata and all: it is of the
        // old metadata.
        let stale = name == b"jbrd" && !same;
        let signed = revision.unsigned
            && (name == b"jumb" && credentials::is_theirs(held) || is_packed(name, held, b"jumb"));
        let secret = redact.any() && !STREAM.contains(&name);
        if !(old || stale || signed || secret) {
            boxed(&mut out, name, &[held]);
        }
    }
    Ok(out)
}

#[cfg(test)]
#[cfg(feature = "metadata")]
mod tests;
