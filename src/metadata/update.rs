//! Metadata changed in a copy of a JPEG, PNG, JPEG XL, TIFF or DNG file, the picture and all else
//! left as they are, and copies without what tells where a photo was taken and by which camera.

use super::editorial::{Editorial, Field, FieldValue};
use super::jpeg_parts::{blanked, is_harmless, tail};
use super::revise::{Revision, Update, placed};
pub(super) use super::spans::Patch;
use super::xmp::{Property, Xmp, XmpValue, ns};
use super::{Gps, Value, chunked, credentials, extended, iptc, read};
use crate::inspect::{Format, GPS_IFD, INTEROP_IFD};
use crate::jpeg_file::{self, APP1, APP2, APP13};
use crate::raster;
use crate::tiff::tags::{EXIF_IFD, MAKER_NOTE, SUB_IFDS};
use crate::tiff::{Entry, Tiff};
use crate::{Error, Result};
use std::ops::Range;

/// What to leave out of a copy.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Redact {
    /// Where the photo was taken and what places it shows: GPS and the fields for places. Not
    /// keywords or captions, which can name them too.
    pub location: bool,
    /// What tells the camera, its owner and this very photo from others: serial numbers, the
    /// owner's name, unique IDs and the original's name. Not the artist or the copyright.
    pub identifiers: bool,
}

impl Redact {
    /// Leaves out both.
    pub const ALL: Self = Self {
        location: true,
        identifiers: true,
    };

    pub(super) fn any(self) -> bool {
        self.location || self.identifiers
    }
}

const DESCRIPTION: u16 = 0x010E;
const ARTIST: u16 = 0x013B;
const COPYRIGHT: u16 = 0x8298;
const STARS: u16 = 0x4746;
const PERCENT: u16 = 0x4749;
const XMP_TAG: u16 = 0x02BC;
const IPTC_TAG: u16 = 0x83BB;
const PHOTOSHOP_TAG: u16 = 0x8649;
/// Photoshop's layers, which can hold other files whole.
const LAYERS_TAG: u16 = 0x935C;
const PRIVATE_DATA: u16 = 0xC634;
const PRIVATE_SAFETY: u16 = 0xC635;
const STRIPS: [u16; 2] = [0x0111, 0x0117];
const TILES: [u16; 2] = [0x0144, 0x0145];
const JPEG_STREAM: [u16; 2] = [0x0201, 0x0202];
const COMPRESSION: u16 = 0x0103;
/// Camera profiles beside the main one, each a DCP file inside this one.
const MORE_PROFILES: u16 = 0xC6F5;

/// Host computer, artist's own XP tags apart: camera owner, image, body and lens IDs of EXIF,
/// then the camera's serial number, the raw data's ID and the original file and its name of DNG,
/// and Leaf's serial number.
pub(super) const IDENTIFIERS: [u16; 11] = [
    0x013C, 0xA420, 0xA430, 0xA431, 0xA435, 0xC62F, 0xC65D, 0xC68B, 0xC68C, 0xC71D, 0xFDE9,
];

/// A copy of the JPEG, PNG, JPEG XL, TIFF or DNG file `bytes` whose XMP is as `change` makes it, and without
/// what `redact` names.
///
/// Where `change` alters a [`Field`] that EXIF or a legacy IPTC record in the file says too, that
/// is altered with it. The picture, the maker note and every other tag stay as they are, and
/// where they are in a TIFF. With anything to redact, the maker note goes, as it is not known
/// where in it a serial number or a place may be; so do a JPEG's comments, the pictures after it
/// and XMP of namespaces this crate does not know; and the pictures inside a file lose theirs too.
/// XMP too long for one segment of a JPEG goes on in further ones.
///
/// A JPEG XL made of a JPEG loses what would put that together again, as its metadata is another
/// now; one without a container is put in one.
///
/// An error is for what cannot be done safely. The other formats are refused: a
/// [`Sidecar`](super::Sidecar) has room for the same. So is a file with Content Credentials, unless
/// there is something to redact, which takes them out: they would not agree with the copy.
/// [`Update`] can have them taken out or along, and changes when and where the photo was taken too.
pub fn updated(
    bytes: &[u8],
    change: impl FnOnce(&mut Xmp) -> Result<()>,
    redact: Redact,
) -> Result<Vec<u8>> {
    let update = Update {
        redact,
        ..Default::default()
    };
    updated_with(bytes, change, &update)
}

/// Whether copies of the file `bytes` can have other metadata, by what kind of file it is.
pub(super) fn is_changeable(bytes: &[u8], format: Format) -> bool {
    match format {
        Format::Jpeg | Format::Dng | Format::Png | Format::Jxl => true,
        Format::Tiff => is_picture(bytes),
        _ => false,
    }
}

pub(super) fn updated_with(
    bytes: &[u8],
    change: impl FnOnce(&mut Xmp) -> Result<()>,
    update: &Update,
) -> Result<Vec<u8>> {
    let (format, redact) = (Format::of(bytes), update.redact);
    if !is_changeable(bytes, format) {
        return Err(unsafe_to(
            "metadata cannot be changed in a file of this format",
        ));
    }
    let revision = &update.revision(bytes)?;
    let out = match format {
        Format::Jpeg => jpeg(bytes, change, redact, revision)?,
        Format::Png => chunked::png(bytes, change, redact, revision)?,
        Format::Jxl => chunked::jxl(bytes, change, redact, revision)?,
        _ => tiff(bytes, change, redact, revision)?,
    };
    if redact.identifiers {
        verify(bytes, &out)?;
    }
    // What nothing places is cleared, and a file can be wrong about where its picture is.
    if redact.any()
        && let Ok(old) = crate::decode(bytes)
        && !crate::decode(&out).is_ok_and(|new| new.data == old.data)
    {
        return Err(unsafe_to("the picture would not stay as it is"));
    }
    Ok(out)
}

pub(super) fn unsafe_to(what: &str) -> Error {
    Error::Unsupported(format!("{what}: use a sidecar"))
}

/// Whether a TIFF is a finished picture, not a camera's raw file.
fn is_picture(bytes: &[u8]) -> bool {
    if raster::is_finished_tiff(bytes) {
        return true;
    }
    let raw = !matches!(
        crate::decode_image(bytes, Format::Tiff, 0),
        Err(Error::Unrecognized(_) | Error::Unsupported(_) | Error::Damaged(_))
    );
    // Canon's CR2 has its name here.
    let plain = bytes
        .get(2..4)
        .is_some_and(|m| m == [42, 0] || m == [0, 42])
        && bytes.get(8..10) != Some(b"CR");
    let tiff = Tiff::new(bytes);
    let first = tiff.and_then(|t| Some((t, t.ifd(t.first_ifd).ok()?)));
    let color = first.and_then(|(t, ifd)| t.uint(&ifd, 0x0106).ok());
    !raw && plain && color.is_some_and(|c| c <= 10)
}

/// Refuses a copy in which what tells the camera is still to be found, somewhere this crate does
/// not know of.
fn verify(before: &[u8], after: &[u8]) -> Result<()> {
    let old = read(before)?;
    let owner = old.tags.iter().find(|t| t.id == 0xA430);
    let owner = owner.and_then(|t| Some(t.text()?.trim().to_owned()));
    for secret in [old.body_serial, old.lens_serial, owner]
        .into_iter()
        .flatten()
    {
        let wide: Vec<u8> = secret.encode_utf16().flat_map(u16::to_le_bytes).collect();
        for form in [secret.as_bytes(), &wide] {
            // Shorter ones turn up among a picture's samples by chance.
            let zeros = secret.bytes().all(|b| b == b'0');
            if form.len() >= 6 && !zeros && after.windows(form.len()).any(|w| w == form) {
                return Err(unsafe_to("an identifier is in a part that is not known"));
            }
        }
    }
    Ok(())
}

/// The fields that a change altered, and what they are now.
pub(super) type Altered = Vec<(Field, Option<FieldValue>)>;

/// The XMP that `change` makes of `old` and `long`, what it went on in, and which fields that
/// altered.
pub(super) fn changed(
    old: Option<&[u8]>,
    long: &[Property],
    change: impl FnOnce(&mut Xmp) -> Result<()>,
    redact: Redact,
    revision: &Revision,
) -> Result<(Xmp, Altered)> {
    let mut xmp = match old.map(Xmp::parse).transpose() {
        // One that does not read must not be written over, but when it is not to be kept.
        Err(e) if !redact.any() => return Err(e),
        old => old.ok().flatten().unwrap_or_default(),
    };
    xmp.properties.extend_from_slice(long);
    // What this changes it has changed everywhere else too.
    revision.change(&mut xmp);
    let before = Editorial::from_xmp(&xmp);
    change(&mut xmp)?;
    let after = Editorial::from_xmp(&xmp);
    let altered = Field::ALL.iter().copied().filter_map(|f| {
        let new = after.get(f);
        (new != before.get(f)).then(|| (f, new.cloned()))
    });
    let mut altered: Altered = altered.collect();
    for (field, value) in &revision.said {
        if !altered.iter().any(|(f, _)| f == field) {
            altered.push((*field, value.clone()));
        }
    }
    redacted(&mut xmp, redact);
    Ok((xmp, altered))
}

/// The namespaces whose properties this crate can tell the meaning of.
pub(super) const KNOWN: [&str; 16] = [
    ns::XMP,
    ns::XMP_RIGHTS,
    ns::XMP_DM,
    ns::DC,
    ns::PHOTOSHOP,
    ns::LIGHTROOM,
    ns::CAMERA_RAW,
    ns::TIFF,
    ns::EXIF,
    ns::EXIF_EX,
    ns::AUX,
    ns::IPTC_CORE,
    ns::IPTC_EXT,
    ns::PLUS,
    ns::DIGIKAM,
    ns::FCS_RAW,
];

/// Takes what `redact` names out of `xmp`.
pub(super) fn redacted(xmp: &mut Xmp, redact: Redact) {
    if !redact.any() {
        return;
    }
    xmp.properties.retain(|p| {
        KNOWN.contains(&p.space.as_str()) && !(p.space == ns::EXIF && p.name == "MakerNote")
    });
    if redact.location {
        let mut said = Editorial::from_xmp(xmp);
        for field in Field::ALL.iter().copied().filter(|f| f.is_place()) {
            said.remove(field);
        }
        // Only fields are taken out, so no value can be of a wrong kind.
        let _ = said.write_to(xmp);
        prune(&mut xmp.properties, &|p| {
            p.name.starts_with("GPS") || p.name.contains("Location") || p.name == "CountryCode"
        });
    }
    if redact.identifiers {
        prune(&mut xmp.properties, &|p| {
            let name = p.name.as_str();
            name.contains("Serial")
                // PLUS's owner of the copyright is no camera's, nor what tells the photo from others.
                || name.contains("Owner") && !name.starts_with("CopyrightOwner")
                || name.ends_with("ImageID")
                || matches!(
                    name,
                    "ImageUniqueID"
                        | "ImageNumber"
                        | "DigitalImageGUID"
                        | "DigImageGUID"
                        | "RegistryId"
                        | "RawFileName"
                        | "DocumentAncestors"
                        | "HostComputer"
                        | "Identifier"
                        | "identifier"
                )
        });
    }
}

/// Takes out the properties `is` holds for, those inside others too.
fn prune(properties: &mut Vec<Property>, is: &impl Fn(&Property) -> bool) {
    properties.retain(|p| !is(p));
    for p in properties {
        prune(&mut p.qualifiers, is);
        if let XmpValue::Struct(inner) | XmpValue::Array(_, inner) = &mut p.value {
            prune(inner, is);
        }
    }
}

/// Legacy records with the `altered` fields as they are now, and without what `redact` names.
fn records(bytes: &[u8], altered: &Altered, redact: Redact) -> Vec<u8> {
    let mut records = iptc::read(bytes);
    let mut said = iptc::editorial(&records);
    for (field, value) in altered {
        match value {
            Some(value) => said.set(*field, value.clone()),
            None => said.remove(*field),
        }
    }
    if redact.location {
        for field in Field::ALL.iter().copied().filter(|f| f.is_place()) {
            said.remove(field);
        }
        // Where what it shows is, by code and by name.
        records.retain(|r| r.record != 2 || !matches!(r.dataset, 26 | 27));
    }
    if redact.any() {
        // The application's own, thumbnails among them.
        records.retain(|r| r.record <= 2 && (r.record != 2 || r.dataset < 200));
    }
    iptc::updated(&records, &said)
}

/// Photoshop's blocks, as [`records`].
fn blocks(bytes: &[u8], altered: &Altered, redact: Redact) -> Vec<u8> {
    let old = iptc::in_blocks(bytes);
    let new = old.map(|b| records(b, altered, redact));
    match (new, redact.any()) {
        // The others have thumbnails, EXIF and XMP of their own.
        (new, true) => iptc::with_blocks(&[], &new.unwrap_or_default()),
        (Some(new), _) if Some(new.as_slice()) != old => iptc::with_blocks(bytes, &new),
        _ => bytes.to_vec(),
    }
}

/// A directory of a [`Patch`]: where it is, and its entries.
type Table = (usize, Vec<Entry>);

impl Patch {
    pub(super) fn new(bytes: &[u8]) -> Result<Self> {
        let mut out = Self {
            bytes: bytes.to_vec(),
            used: Vec::new(),
        };
        out.used = out.parts()?;
        Ok(out)
    }

    fn tiff(&self) -> Result<Tiff<'_>> {
        Tiff::new(&self.bytes).ok_or_else(|| "file holds no TIFF".into())
    }

    /// Every directory that TIFF, EXIF and DNG have, but not the maker note's.
    fn tables(&self) -> Result<Vec<Table>> {
        let tiff = self.tiff()?;
        let mut out: Vec<Table> = Vec::new();
        let mut todo = vec![tiff.first_ifd];
        while let Some(at) = todo.pop() {
            if out.iter().any(|t| t.0 == at) {
                continue;
            }
            if out.len() >= 256 {
                return Err(unsafe_to("file has too many directories"));
            }
            let ifd = tiff.ifd(at)?;
            if at + 2 + ifd.entries().len() * 12 + 4 > self.bytes.len() {
                return Err(unsafe_to("a directory is cut short"));
            }
            for tag in [SUB_IFDS, EXIF_IFD, GPS_IFD, INTEROP_IFD] {
                let places = tiff.get(&ifd, tag).ok().flatten().unwrap_or_default();
                todo.extend(places.into_iter().map(|v| v as usize));
            }
            // An EXIF directory's is most often nonsense, which nothing follows.
            let chained = out.is_empty() || ifd.has(STRIPS[0]) || ifd.has(TILES[0]);
            let next = tiff
                .next_ifd(at)
                .filter(|_| chained || ifd.has(JPEG_STREAM[0]));
            todo.extend(next.filter(|&n| tiff.ifd(n).is_ok()));
            out.push((at, ifd.entries().to_vec()));
        }
        Ok(out)
    }

    /// Where the values of `e` are, if not in the entry.
    fn values(&self, e: Entry) -> Result<Option<Range<usize>>> {
        let Some(size) = e.size().filter(|&s| s > 4) else {
            return Ok(None);
        };
        let start = self.tiff()?.start(e, size)?;
        let end = start.saturating_add(size);
        match end <= self.bytes.len() {
            true => Ok(Some(start..end)),
            false => Err(unsafe_to("a tag's values lie outside the file")),
        }
    }

    fn numbers(&self, table: &Table, tag: u16) -> Vec<usize> {
        let ifd = self.tiff().and_then(|t| t.ifd(table.0)).unwrap_or_default();
        let values = self.tiff().and_then(|t| t.get(&ifd, tag)).ok().flatten();
        let values = values.unwrap_or_default().into_iter();
        values.map(|v| v as usize).collect()
    }

    /// Where a directory's picture is.
    fn picture(&self, table: &Table) -> Vec<Range<usize>> {
        let mut out = Vec::new();
        for [offsets, lengths] in [STRIPS, TILES, JPEG_STREAM] {
            let offsets = self.numbers(table, offsets).into_iter();
            let lengths = self.numbers(table, lengths);
            out.extend(offsets.zip(lengths).map(|(at, n)| at..at.saturating_add(n)));
        }
        // DJI states the length of an uncompressed strip as if its rows were as long as the
        // active area's.
        let one = |tag| self.numbers(table, tag).first().copied().unwrap_or(1);
        if let [strip] = out.as_mut_slice()
            && one(COMPRESSION) == 1
        {
            let row = one(0x0100).saturating_mul(one(0x0102)).div_ceil(8);
            let all = row.saturating_mul(one(0x0101)).saturating_mul(one(0x0115));
            let end = strip.start.saturating_add(all).min(self.bytes.len());
            strip.end = strip.end.max(end);
        }
        out
    }

    fn parts(&self) -> Result<Vec<Range<usize>>> {
        let mut out = vec![Range { start: 0, end: 8 }];
        for table in &self.tables()? {
            out.push(table.0..table.0 + 2 + table.1.len() * 12 + 4);
            for e in &table.1 {
                // Some cameras leave rubbish in a tag nobody reads; it is not touched.
                out.extend(self.values(*e).ok().flatten());
            }
            out.extend(self.picture(table));
            for at in self.numbers(table, MORE_PROFILES) {
                out.extend(self.profile(at).unwrap_or_default());
            }
        }
        Ok(out)
    }

    /// The parts of the camera profile at `at`, whose places are counted from there.
    fn profile(&self, at: usize) -> Option<Vec<Range<usize>>> {
        let tiff = Tiff::like(self.bytes.get(at..)?, self.tiff().ok()?.little)?;
        let ifd = tiff.ifd(tiff.first_ifd).ok()?;
        let table = tiff.first_ifd..tiff.first_ifd + 2 + ifd.entries().len() * 12 + 4;
        let values = ifd.entries().iter().filter_map(|&e| {
            let size = e.size().filter(|&s| s > 4)?;
            let start = tiff.start(e, size).ok()?;
            Some(start..start.saturating_add(size))
        });
        let parts = [0..8, table].into_iter().chain(values);
        let from = parts.map(|p| at + p.start..at.saturating_add(p.end));
        Some(from.collect())
    }

    fn store(&mut self, at: usize, value: usize, width: usize) -> Result<()> {
        let little = self.tiff()?.little;
        match self.write_word(at, value, width, little) {
            true => Ok(()),
            false => Err(unsafe_to("file would grow past what a TIFF can hold")),
        }
    }

    /// Where a directory is: the first, or the one that the first's tag `under` gives the place of.
    fn directory(&self, under: Option<u16>) -> Result<Option<usize>> {
        let tiff = self.tiff()?;
        let Some(under) = under else {
            return Ok(Some(tiff.first_ifd));
        };
        let at = tiff.get(&tiff.ifd(tiff.first_ifd)?, under)?;
        let at = at.and_then(|v| Some(*v.first()? as usize));
        Ok(at.filter(|&at| tiff.ifd(at).is_ok()))
    }

    /// Gives `tag` of the first directory `data`, as values of type `kind`.
    fn set(&mut self, tag: u16, kind: u16, data: &[u8]) -> Result<()> {
        self.set_in(None, tag, kind, data)
    }

    /// [`Patch::set`] in the directory `under`, which is made if there is none.
    fn set_in(&mut self, under: Option<u16>, tag: u16, kind: u16, data: &[u8]) -> Result<()> {
        let at = match (self.directory(under)?, under) {
            (Some(at), _) => at,
            (None, under) => {
                let at = self.append(&[0; 6]);
                let place = Value::Long(vec![at as u32]);
                let under = under.ok_or("TIFF has no directory")?;
                self.set_in(None, under, 4, &encoded(&place, self.tiff()?.little).1)?;
                if under == EXIF_IFD {
                    // The version, which every one has.
                    self.set_in(Some(under), 0x9000, 7, b"0232")?;
                }
                self.directory(Some(under))?
                    .ok_or("TIFF has no directory")?
            }
        };
        let mut ifd = self.tiff()?.ifd(at)?;
        if !ifd.has(tag) {
            // The directory has no room for one more: it moves to the end, where its values stay.
            let n = ifd.entries().len();
            let table = at + 2..at + 2 + n * 12;
            let place = ifd.entries().iter().filter(|e| e.tag < tag).count();
            let mut entries = self.bytes[table].to_vec();
            entries.splice(place * 12..place * 12, [0; 12]);
            let next = self.bytes[at + 2 + n * 12..at + 6 + n * 12].to_vec();
            let whole = [&[0, 0][..], &entries, &next].concat();
            let moved = self.append(&whole);
            self.store(moved, n + 1, 2)?;
            self.store(moved + 2 + place * 12, usize::from(tag), 2)?;
            self.store(moved + 4 + place * 12, usize::from(kind), 2)?;
            let place = match under {
                None => 4,
                Some(under) => {
                    let tiff = self.tiff()?;
                    let own = tiff.ifd(tiff.first_ifd)?.find(under);
                    own.ok_or("TIFF tag went missing")?.field
                }
            };
            self.store(place, moved, 4)?;
            ifd = self.tiff()?.ifd(moved)?;
        }
        let e = ifd.find(tag).ok_or("TIFF tag went missing")?;
        let old = self.values(e)?;
        if data.len() <= 4 {
            if let Some(old) = old {
                self.clear(old);
            }
            let field = &mut self.bytes[e.field..e.field + 4];
            field.fill(0);
            field[..data.len()].copy_from_slice(data);
        } else {
            let at = self.replace(old, data);
            self.store(e.field, at, 4)?;
        }
        self.store(e.field - 6, usize::from(kind), 2)?;
        let width = Entry {
            count: 1,
            kind,
            ..e
        }
        .size()
        .unwrap_or(1);
        self.store(e.field - 4, data.len() / width, 4)
    }

    /// Empties the GPS directory of the directory at `at`.
    fn remove_gps(&mut self, at: usize) -> Result<()> {
        let table = (at, self.tiff()?.ifd(at)?.entries().to_vec());
        for place in self.numbers(&table, GPS_IFD) {
            let ifd = self.tiff()?.ifd(place)?;
            let gps: Vec<u16> = ifd.entries().iter().map(|e| e.tag).collect();
            self.remove(place, &gps)?;
        }
        Ok(())
    }

    /// Takes `tags` out of the directory at `at`, and what their values were out of the file.
    fn remove(&mut self, at: usize, tags: &[u16]) -> Result<()> {
        for &tag in tags {
            let ifd = self.tiff()?.ifd(at)?;
            let n = ifd.entries().len();
            let Some(i) = ifd.entries().iter().position(|e| e.tag == tag) else {
                continue;
            };
            if let Some(old) = self.values(ifd.entries()[i]).ok().flatten() {
                self.clear(old);
            }
            if !self.close_up(at, n, i) {
                return Err(unsafe_to("a directory is cut short"));
            }
            self.store(at, n - 1, 2)?;
        }
        Ok(())
    }
}

/// The type of `value` and its bytes, in either order. Only the types that are put in files here.
fn encoded(value: &Value, little: bool) -> (u16, Vec<u8>) {
    let long = |v: u32| match little {
        true => v.to_le_bytes(),
        false => v.to_be_bytes(),
    };
    match value {
        Value::Byte(v) => (1, v.clone()),
        Value::Ascii(v) => (2, v.clone()),
        Value::Long(v) => (4, v.iter().flat_map(|&v| long(v)).collect()),
        Value::Rational(v) => {
            let each = v.iter().flat_map(|&(a, b)| [long(a), long(b)]);
            (5, each.flatten().collect())
        }
        _ => (7, Vec::new()),
    }
}

/// Changes the tags that `revision` does.
pub(super) fn revise(patch: &mut Patch, revision: &Revision) -> Result<()> {
    if revision.no_gps {
        let first = patch.tiff()?.first_ifd;
        patch.remove_gps(first)?;
        patch.remove(first, &[GPS_IFD])?;
    }
    for (under, tag, value) in &revision.tags {
        match value {
            Some(value) => {
                let (kind, data) = encoded(value, patch.tiff()?.little);
                patch.set_in(*under, *tag, kind, &data)?;
            }
            None => {
                if let Some(at) = patch.directory(*under)? {
                    patch.remove(at, &[*tag])?;
                }
            }
        }
    }
    if revision.unsigned {
        let first = patch.tiff()?.first_ifd;
        patch.remove(first, &[credentials::TAG])?;
    }
    Ok(())
}

fn tiff(
    bytes: &[u8],
    change: impl FnOnce(&mut Xmp) -> Result<()>,
    redact: Redact,
    revision: &Revision,
) -> Result<Vec<u8>> {
    let mut patch = Patch::new(bytes)?;
    let data = |patch: &Patch, tag: u16| -> Result<Option<Vec<u8>>> {
        let tiff = patch.tiff()?;
        let ifd = tiff.ifd(tiff.first_ifd)?;
        let Some(e) = ifd.find(tag) else {
            return Ok(None);
        };
        let at = tiff.start(e, e.size().ok_or("TIFF tag has an unknown type")?)?;
        let range = at..at.saturating_add(e.size().unwrap_or(0));
        let found = patch.bytes.get(range).map(<[u8]>::to_vec);
        found
            .map(Some)
            .ok_or_else(|| unsafe_to("a tag's values lie outside the file"))
    };
    let old = data(&patch, XMP_TAG)?.filter(|p| p.iter().any(|&b| b != 0 && b != b' '));
    let (xmp, altered) = changed(old.as_deref(), &[], change, redact, revision)?;
    revise(&mut patch, revision)?;
    if redact.any() {
        redact_tiff(&mut patch, redact, true)?;
    }
    if old.is_some() || !xmp.properties.is_empty() {
        let packet = xmp.to_packet()?;
        if old.as_deref() != Some(packet.as_bytes()) {
            patch.set(XMP_TAG, 1, packet.as_bytes())?;
        }
    }
    sync(&mut patch, &altered)?;
    let mut legacy: Option<Vec<u8>> = None;
    for (tag, blocked) in [(IPTC_TAG, false), (PHOTOSHOP_TAG, true)] {
        let Some(old) = data(&patch, tag)? else {
            continue;
        };
        let new = match blocked {
            true => {
                let new = blocks(&old, &altered, redact);
                match &legacy {
                    Some(legacy) => iptc::with_digest(&new, legacy),
                    None => new,
                }
            }
            false => records(&old, &altered, redact),
        };
        // What does not start as records do is of a writer this crate cannot follow.
        let read = blocked || old.first() == Some(&0x1C);
        if (altered.is_empty() && !redact.any()) || new == old {
            continue;
        }
        if !blocked {
            legacy = Some(if read { new.clone() } else { Vec::new() });
        }
        match read && !new.is_empty() {
            true => patch.set(tag, if blocked { 1 } else { 7 }, &new)?,
            false => {
                let first = patch.tiff()?.first_ifd;
                patch.remove(first, &[tag])?;
            }
        }
    }
    Ok(patch.bytes)
}

/// Has EXIF's tags say what the `altered` fields do now, where it has them.
pub(super) fn sync(patch: &mut Patch, altered: &Altered) -> Result<()> {
    for (field, value) in altered {
        if *field == Field::Position {
            let latitude = match patch.directory(Some(GPS_IFD))? {
                Some(at) => patch.tiff()?.ifd(at)?.has(2),
                None => false,
            };
            if latitude {
                let mut place = Revision::default();
                match value {
                    Some(FieldValue::Point(north, east)) => {
                        let mut gps = Gps::default();
                        (gps.latitude, gps.longitude) = (Some(*north), Some(*east));
                        placed(None, &gps, &mut place)?;
                    }
                    _ => place.no_gps = true,
                }
                revise(patch, &place)?;
            }
            continue;
        }
        // Windows's own, in UTF-16.
        let wide = match field {
            Field::Title => 0x9C9B,
            Field::Caption => 0x9C9C,
            Field::Creators => 0x9C9D,
            Field::Keywords => 0x9C9E,
            _ => 0,
        };
        let tiff = patch.tiff()?;
        let first = tiff.first_ifd;
        if tiff.ifd(first)?.has(wide) {
            let text = value.as_ref().map(|v| v.texts().join(";") + "\0");
            match text {
                Some(text) => {
                    let words = text.encode_utf16().flat_map(u16::to_le_bytes);
                    patch.set(wide, 1, &words.collect::<Vec<u8>>())?;
                }
                None => patch.remove(first, &[wide])?,
            }
        }
        let tag = match field {
            Field::Caption => DESCRIPTION,
            Field::Creators => ARTIST,
            Field::Rights => COPYRIGHT,
            Field::Rating => STARS,
            _ => continue,
        };
        let tiff = patch.tiff()?;
        let first = tiff.first_ifd;
        if !tiff.ifd(first)?.has(tag) {
            continue;
        }
        match value {
            Some(FieldValue::Number(n)) => {
                let little = tiff.little;
                let word = *n as u16;
                let word = if little {
                    word.to_le_bytes()
                } else {
                    word.to_be_bytes()
                };
                patch.set(tag, 3, &word)?;
                // It may have moved.
                let first = patch.tiff()?.first_ifd;
                patch.remove(first, &[PERCENT])?;
            }
            Some(value) => {
                let mut text = value.texts().join("; ").into_bytes();
                text.push(0);
                patch.set(tag, 2, &text)?;
            }
            None => patch.remove(first, &[tag])?,
        }
    }
    Ok(())
}

/// Takes out what `redact` names. With `main`, the first directory's own XMP, IPTC and Photoshop
/// blocks stay, for [`tiff`] to write again without it.
pub(super) fn redact_tiff(patch: &mut Patch, redact: Redact, main: bool) -> Result<()> {
    let tables = patch.tables()?;
    let first = patch.tiff()?.first_ifd;
    for (at, entries) in &tables {
        let has = |tag| entries.iter().any(|e| e.tag == tag);
        if has(LAYERS_TAG) {
            return Err(unsafe_to("Photoshop's layers cannot be searched"));
        }
        let mut gone = vec![MAKER_NOTE, PRIVATE_DATA, PRIVATE_SAFETY, credentials::TAG];
        if !main || *at != first {
            gone.extend([XMP_TAG, IPTC_TAG, PHOTOSHOP_TAG]);
        }
        if redact.identifiers {
            gone.extend(IDENTIFIERS);
        }
        if redact.location && has(GPS_IFD) {
            patch.remove_gps(*at)?;
            gone.push(GPS_IFD);
        }
        // A picture in a JPEG of its own has metadata of its own.
        let own: Vec<_> = match patch.numbers(&(*at, entries.clone()), COMPRESSION).first() {
            Some(6 | 7) | None => patch.picture(&(*at, entries.clone())),
            _ => Vec::new(),
        };
        let table = (*at, entries.clone());
        for [offsets, lengths] in [STRIPS, TILES, JPEG_STREAM] {
            if patch.numbers(&table, offsets).len() != patch.numbers(&table, lengths).len() {
                return Err(unsafe_to("where a picture ends is not said"));
            }
        }
        patch.remove(*at, &gone)?;
        for range in own {
            if let Some(jpeg) = patch.bytes.get(range.clone())
                && jpeg.starts_with(&[0xFF, 0xD8])
            {
                let clean = redact_inside(jpeg, redact)?;
                patch.bytes[range].copy_from_slice(&clean);
            }
        }
    }
    // What nothing places any more, or never did.
    let mut kept = patch.parts()?;
    kept.sort_by_key(|p| p.start);
    match patch.keep_only(kept) {
        true => Ok(()),
        false => Err(unsafe_to("the file's parts are in no order")),
    }
}

/// A JPEG inside another file without what `redact` names, and as long as it was.
fn redact_inside(jpeg: &[u8], redact: Redact) -> Result<Vec<u8>> {
    let (mut out, all) = blanked(jpeg).ok_or_else(|| unsafe_to("a picture inside has no end"))?;
    for s in all.into_iter().filter(|s| s.marker == APP1) {
        let Some(exif) = jpeg[s.start..s.end].strip_prefix(jpeg_file::EXIF) else {
            continue;
        };
        // Its orientation and colours stay, if it reads.
        let clean = Patch::new(exif).and_then(|mut p| {
            redact_tiff(&mut p, redact, false)?;
            Ok(p.bytes)
        });
        if let Ok(clean) = clean {
            out[s.start..s.end].copy_from_slice(&[jpeg_file::EXIF, &clean].concat());
        }
    }
    Ok(out)
}

const MPF: &[u8] = b"MPF\0";

/// Adds a segment to `head`.
fn add(head: &mut Vec<u8>, marker: u8, parts: &[&[u8]]) -> Result<()> {
    let body = parts.concat();
    let len = u16::try_from(body.len() + 2)
        .map_err(|_| unsafe_to("metadata does not fit in a JPEG segment"))?;
    head.extend([0xFF, marker]);
    head.extend(len.to_be_bytes());
    head.extend(body);
    Ok(())
}

fn jpeg(
    bytes: &[u8],
    change: impl FnOnce(&mut Xmp) -> Result<()>,
    redact: Redact,
    revision: &Revision,
) -> Result<Vec<u8>> {
    let segments = jpeg_file::segments(bytes);
    let scan = segments.last().filter(|s| s.marker == jpeg_file::SOS);
    let scan = scan
        .ok_or_else(|| unsafe_to("JPEG's segments do not read"))?
        .start
        - 4;
    if redact.any() && crate::camera::headerless::broadcom_size(bytes).is_some() {
        return Err(unsafe_to("JPEG has a sensor's samples after it"));
    }
    let main = jpeg_file::named(bytes, APP1, jpeg_file::XMP);
    // What was too long for one segment, and went on in others.
    let long = jpeg_file::xmp(bytes).and_then(|(_, rest)| Xmp::parse(&rest?).ok());
    let long = long.unwrap_or_default().properties;
    let mut same = true;
    let change = |xmp: &mut Xmp| {
        change(xmp)?;
        same = long.iter().all(|p| xmp.properties.contains(p));
        Ok(())
    };
    let (xmp, altered) = changed(main.first().copied(), &long, change, redact, revision)?;
    let mut head = vec![0xFF, 0xD8];
    // Those segments stay as they are, if what is left has room in the first.
    let mut own = xmp.clone();
    own.properties.retain(|p| !long.contains(p));
    let own = [jpeg_file::XMP, own.to_packet()?.as_bytes()].concat();
    let stays = same && !redact.any() && own.len() <= extended::ROOM;
    let packets = match stays {
        _ if main.is_empty() && xmp.properties.is_empty() => Vec::new(),
        true => vec![own],
        false => {
            let more = xmp.get(ns::XMP_NOTE, extended::NAMES_REST).is_some();
            if more && long.is_empty() && !redact.any() {
                return Err(unsafe_to("what the JPEG's XMP goes on with does not read"));
            }
            extended::segments(xmp, "")?
        }
    };
    // After EXIF, which must come first, and any JFIF before it.
    let mut place = segments
        .iter()
        .take_while(|s| {
            let exif = s.marker == APP1 && bytes[s.start..s.end].starts_with(jpeg_file::EXIF);
            s.marker == 0xE0 || exif
        })
        .count();
    let mut directory = None;
    let mut none = !segments
        .iter()
        .any(|s| s.marker == APP1 && bytes[s.start..s.end].starts_with(jpeg_file::EXIF));
    let signed = match revision.unsigned {
        true => credentials::numbers(bytes),
        false => Vec::new(),
    };
    for s in &segments {
        if place == 0 {
            if std::mem::take(&mut none)
                && let Some(exif) = chunked::exif_as(None, &altered, redact, revision)?
            {
                add(&mut head, APP1, &[jpeg_file::EXIF, &exif])?;
            }
            for packet in &packets {
                add(&mut head, APP1, &[packet])?;
            }
        }
        place = place.wrapping_sub(1);
        if s.start - 4 == scan {
            break;
        }
        let body = &bytes[s.start..s.end];
        match s.marker {
            APP1 if body.starts_with(jpeg_file::XMP) => {}
            APP1 if !stays && body.starts_with(jpeg_file::EXTENDED_XMP) => {}
            APP1 if body.starts_with(jpeg_file::EXIF) => {
                let exif = &body[jpeg_file::EXIF.len()..];
                let new = chunked::exif_as(Some(exif), &altered, redact, revision)?;
                add(
                    &mut head,
                    APP1,
                    &[jpeg_file::EXIF, &new.unwrap_or_default()],
                )?;
            }
            APP13 if body.starts_with(jpeg_file::PHOTOSHOP) => {
                let new = blocks(&body[jpeg_file::PHOTOSHOP.len()..], &altered, redact);
                if !new.is_empty() {
                    add(&mut head, APP13, &[jpeg_file::PHOTOSHOP, &new])?;
                }
            }
            _ if redact.any() && !is_harmless(bytes, s) => {}
            marker if credentials::is_part(marker, body, &signed) => {}
            marker => {
                if marker == APP2 && body.starts_with(MPF) {
                    directory = Some((s.start + MPF.len(), head.len() + 4 + MPF.len()));
                }
                add(&mut head, marker, &[body])?;
            }
        }
    }
    let grown = head.len() as i64 - scan as i64;
    let mut out = head;
    match redact.any() {
        // Other pictures and films follow in some files, with metadata of their own.
        true => out.extend(tail(bytes).ok_or_else(|| unsafe_to("JPEG has no end"))?),
        false => out.extend_from_slice(&bytes[scan..]),
    }
    if let Some((was, is)) = directory {
        move_pictures(&mut out, is, grown - (is as i64 - was as i64), grown)?;
    }
    Ok(out)
}

/// Corrects what the multi-picture directory at `at` says of where the other pictures are, now
/// that they are `farther` from it, and of the first one's length, which has `grown`.
fn move_pictures(out: &mut [u8], at: usize, farther: i64, grown: i64) -> Result<()> {
    const ENTRIES: u16 = 0xB002;
    let bad = || unsafe_to("JPEG's directory of pictures does not read");
    let (list, little) = {
        let tiff = Tiff::new(&out[at..]).ok_or_else(bad)?;
        let list = tiff.bytes_at(&tiff.ifd(tiff.first_ifd)?, ENTRIES)?;
        (
            list.map(|(from, b)| at + from..at + from + b.len()),
            tiff.little,
        )
    };
    for (i, entry) in out[list.ok_or_else(bad)?]
        .as_chunks_mut::<16>()
        .0
        .iter_mut()
        .enumerate()
    {
        // Its length, then its place, which is 0 for the first.
        let (field, by) = if i == 0 { (4, grown) } else { (8, farther) };
        let word: [u8; 4] = [0, 1, 2, 3].map(|k| entry[field + k]);
        let value = if little {
            u32::from_le_bytes(word)
        } else {
            u32::from_be_bytes(word)
        };
        if value == 0 {
            continue;
        }
        let value = u32::try_from(i64::from(value) + by).map_err(|_| bad())?;
        let word = if little {
            value.to_le_bytes()
        } else {
            value.to_be_bytes()
        };
        entry[field..field + 4].copy_from_slice(&word);
    }
    Ok(())
}

#[cfg(test)]
#[cfg(feature = "metadata")]
mod tests;
