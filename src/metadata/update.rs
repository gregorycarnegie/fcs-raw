//! Metadata changed in a copy of a JPEG, TIFF or DNG file, the picture and all else left as they
//! are, and copies without what tells where a photo was taken and by which camera.

use super::editorial::{Editorial, Field, FieldValue};
use super::xmp::{Property, Xmp, XmpValue, ns};
use super::{iptc, read};
use crate::inspect::{Format, GPS_IFD, INTEROP_IFD};
use crate::jpeg_file::{self, APP1, APP2, APP13, Segment};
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

    fn any(self) -> bool {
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

/// Host computer, artist's own XP tags apart: camera owner, image, body and lens IDs of EXIF,
/// then the camera's serial number, the raw data's ID and the original file and its name of DNG,
/// and Leaf's serial number.
pub(super) const IDENTIFIERS: [u16; 11] = [
    0x013C, 0xA420, 0xA430, 0xA431, 0xA435, 0xC62F, 0xC65D, 0xC68B, 0xC68C, 0xC71D, 0xFDE9,
];

/// A copy of the JPEG, TIFF or DNG file `bytes` whose XMP is as `change` makes it, and without
/// what `redact` names.
///
/// Where `change` alters a [`Field`] that EXIF or a legacy IPTC record in the file says too, that
/// is altered with it. The picture, the maker note and every other tag stay as they are, and
/// where they are in a TIFF. With anything to redact, the maker note goes, as it is not known
/// where in it a serial number or a place may be; so do a JPEG's comments, the pictures after it
/// and XMP of namespaces this crate does not know; and the pictures inside a file lose theirs too.
/// XMP that a JPEG has in several segments goes into one, or if it is too long for that, without
/// what was in the further ones.
///
/// An error is for what cannot be done safely. The other formats are refused: a
/// [`Sidecar`](super::Sidecar) has room for the same.
pub fn updated(
    bytes: &[u8],
    change: impl FnOnce(&mut Xmp) -> Result<()>,
    redact: Redact,
) -> Result<Vec<u8>> {
    let format = Format::of(bytes);
    let out = match format {
        Format::Jpeg => jpeg(bytes, change, redact)?,
        Format::Dng => tiff(bytes, change, redact)?,
        Format::Tiff if is_picture(bytes) => tiff(bytes, change, redact)?,
        _ => {
            return Err(unsafe_to(
                "metadata cannot be changed in a file of this format",
            ));
        }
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

fn unsafe_to(what: &str) -> Error {
    Error::Unsupported(format!("{what}: use a sidecar"))
}

/// Whether a TIFF is a finished picture, not a camera's raw file.
fn is_picture(bytes: &[u8]) -> bool {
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
type Altered = Vec<(Field, Option<FieldValue>)>;

/// The XMP that `change` makes of `old` and `long`, what it went on in, and which fields that
/// altered.
fn changed(
    old: Option<&[u8]>,
    long: &[Property],
    change: impl FnOnce(&mut Xmp) -> Result<()>,
    redact: Redact,
) -> Result<(Xmp, Altered)> {
    let mut xmp = match old.map(Xmp::parse).transpose() {
        // One that does not read must not be written over, but when it is not to be kept.
        Err(e) if !redact.any() => return Err(e),
        old => old.ok().flatten().unwrap_or_default(),
    };
    xmp.properties.extend_from_slice(long);
    let before = Editorial::from_xmp(&xmp);
    change(&mut xmp)?;
    let after = Editorial::from_xmp(&xmp);
    let altered = Field::ALL.into_iter().filter_map(|f| {
        let new = after.get(f);
        (new != before.get(f)).then(|| (f, new.cloned()))
    });
    let altered = altered.collect();
    redacted(&mut xmp, redact);
    Ok((xmp, altered))
}

/// The namespaces whose properties this crate can tell the meaning of.
pub(super) const KNOWN: [&str; 15] = [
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
        for field in Field::ALL.into_iter().filter(|f| f.is_place()) {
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
                || name.contains("Owner")
                || matches!(
                    name,
                    "ImageUniqueID" | "ImageNumber" | "RawFileName" | "DocumentAncestors"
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
        for field in Field::ALL.into_iter().filter(|f| f.is_place()) {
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

/// A TIFF being changed in place: what was in it stays where it was, but for what is replaced.
struct Patch {
    bytes: Vec<u8>,
    /// Where each part of it is that this crate knows of, the header first.
    used: Vec<Range<usize>>,
}

/// A directory of a [`Patch`]: where it is, and its entries.
type Table = (usize, Vec<Entry>);

impl Patch {
    fn new(bytes: &[u8]) -> Result<Self> {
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
        }
        Ok(out)
    }

    /// Whether nothing else known lies in `range`, whose own part is there once.
    fn is_alone(&self, range: &Range<usize>) -> bool {
        let meet = |p: &&Range<usize>| p.start < range.end && range.start < p.end;
        self.used.iter().filter(meet).count() <= 1
    }

    /// Zeros what was in `range`, if it was there alone.
    fn clear(&mut self, range: Range<usize>) {
        if self.is_alone(&range) {
            self.bytes[range.clone()].fill(0);
            self.used.retain(|p| *p != range);
        }
    }

    fn store(&mut self, at: usize, value: usize, width: usize) -> Result<()> {
        let little = self.tiff()?.little;
        let value = u32::try_from(value)
            .map_err(|_| unsafe_to("file would grow past what a TIFF can hold"))?;
        let all = match (little, width) {
            (true, _) => value.to_le_bytes()[..width].to_vec(),
            (false, _) => value.to_be_bytes()[4 - width..].to_vec(),
        };
        self.bytes[at..at + width].copy_from_slice(&all);
        Ok(())
    }

    /// Adds `data` at the end, at an even place; where that is.
    fn append(&mut self, data: &[u8]) -> usize {
        if !self.bytes.len().is_multiple_of(2) {
            self.bytes.push(0);
        }
        let at = self.bytes.len();
        self.bytes.extend(data);
        self.used.push(at..at + data.len());
        at
    }

    /// Gives `tag` of the first directory `data`, as bytes of type `kind`.
    fn set(&mut self, tag: u16, kind: u16, data: &[u8]) -> Result<()> {
        let at = self.tiff()?.first_ifd;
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
            self.store(4, moved, 4)?;
            ifd = self.tiff()?.ifd(moved)?;
        }
        let e = ifd.find(tag).ok_or("TIFF tag went missing")?;
        let old = self.values(e)?;
        let place = match old {
            _ if data.len() <= 4 => None,
            Some(old) if data.len() <= old.len() && self.is_alone(&old) => Some(old.start),
            _ => Some(usize::MAX),
        };
        if let Some(old) = self.values(e)? {
            self.clear(old);
        }
        self.bytes[e.field..e.field + 4].fill(0);
        match place {
            None => self.bytes[e.field..e.field + data.len()].copy_from_slice(data),
            Some(usize::MAX) => {
                let at = self.append(data);
                self.store(e.field, at, 4)?;
            }
            Some(at) => {
                self.bytes[at..at + data.len()].copy_from_slice(data);
                self.used.push(at..at + data.len());
                self.store(e.field, at, 4)?;
            }
        }
        self.store(e.field - 6, usize::from(kind), 2)?;
        self.store(e.field - 4, data.len(), 4)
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
            // Those after it move up, and the offset of the next directory with them.
            let (from, end) = (at + 2 + i * 12, at + 2 + n * 12 + 4);
            self.bytes.copy_within(from + 12..end, from);
            self.bytes[end - 12..end].fill(0);
            self.store(at, n - 1, 2)?;
        }
        Ok(())
    }
}

fn tiff(
    bytes: &[u8],
    change: impl FnOnce(&mut Xmp) -> Result<()>,
    redact: Redact,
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
    let (xmp, altered) = changed(old.as_deref(), &[], change, redact)?;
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
    for (tag, blocked) in [(IPTC_TAG, false), (PHOTOSHOP_TAG, true)] {
        let Some(old) = data(&patch, tag)? else {
            continue;
        };
        let new = match blocked {
            true => blocks(&old, &altered, redact),
            false => records(&old, &altered, redact),
        };
        // What does not start as records do is of a writer this crate cannot follow.
        let read = blocked || old.first() == Some(&0x1C);
        if (altered.is_empty() && !redact.any()) || new == old {
            continue;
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
fn sync(patch: &mut Patch, altered: &Altered) -> Result<()> {
    for (field, value) in altered {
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
                // The count is of values, not bytes.
                let e = patch.tiff()?.ifd(first)?.find(tag);
                let e = e.ok_or("TIFF tag went missing")?;
                patch.store(e.field - 4, 1, 4)?;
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
fn redact_tiff(patch: &mut Patch, redact: Redact, main: bool) -> Result<()> {
    let tables = patch.tables()?;
    let first = patch.tiff()?.first_ifd;
    for (at, entries) in &tables {
        let has = |tag| entries.iter().any(|e| e.tag == tag);
        if has(LAYERS_TAG) {
            return Err(unsafe_to("Photoshop's layers cannot be searched"));
        }
        let mut gone = vec![MAKER_NOTE, PRIVATE_DATA, PRIVATE_SAFETY];
        if !main || *at != first {
            gone.extend([XMP_TAG, IPTC_TAG, PHOTOSHOP_TAG]);
        }
        if redact.identifiers {
            gone.extend(IDENTIFIERS);
        }
        if redact.location && has(GPS_IFD) {
            for place in patch.numbers(&(*at, entries.clone()), GPS_IFD) {
                let gps: Vec<u16> = patch
                    .tiff()?
                    .ifd(place)?
                    .entries()
                    .iter()
                    .map(|e| e.tag)
                    .collect();
                patch.remove(place, &gps)?;
            }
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
    let mut at = 0;
    for part in &kept {
        let start = part.start.min(patch.bytes.len());
        if at < start {
            patch.bytes[at..start].fill(0);
        }
        at = at.max(part.end).min(patch.bytes.len());
    }
    patch.bytes[at..].fill(0);
    patch.used = kept;
    Ok(())
}

/// A JPEG inside another file without what `redact` names, and as long as it was.
fn redact_inside(jpeg: &[u8], redact: Redact) -> Result<Vec<u8>> {
    let mut out = jpeg.to_vec();
    let (later, end) =
        jpeg_file::after_scan(jpeg).ok_or_else(|| unsafe_to("a picture inside has no end"))?;
    for s in jpeg_file::segments(jpeg).into_iter().chain(later) {
        let body = &jpeg[s.start..s.end];
        let exif = body
            .strip_prefix(jpeg_file::EXIF)
            .filter(|_| s.marker == APP1);
        if let Some(exif) = exif {
            // Its orientation and colours stay.
            let at = s.start + jpeg_file::EXIF.len();
            let clean = Patch::new(exif).and_then(|mut p| {
                redact_tiff(&mut p, redact, false)?;
                Ok(p.bytes)
            });
            match clean {
                Ok(clean) => out[at..s.end].copy_from_slice(&clean),
                Err(_) => out[s.start..s.end].fill(0),
            }
        } else if !is_harmless(&s, body) {
            out[s.start..s.end].fill(0);
        }
    }
    out[end..].fill(0);
    Ok(out)
}

/// Whether a segment is the picture's, or says only what its colours are.
fn is_harmless(s: &Segment, body: &[u8]) -> bool {
    match s.marker {
        APP2 => body.starts_with(jpeg_file::ICC),
        // JFIF's first segment, without its thumbnail's, and Adobe's.
        0xE0 => body.starts_with(b"JFIF\0"),
        0xEE => body.starts_with(b"Adobe"),
        0xE1..=0xEF | 0xFE => false,
        _ => true,
    }
}

const MPF: &[u8] = b"MPF\0";

/// What a segment holds beside its length and the packet's name.
const LONGEST_PACKET: usize = 0xFFFF - 2 - jpeg_file::XMP.len();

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
    let (mut xmp, altered) = changed(main.first().copied(), &long, change, redact)?;
    let shorten = |xmp: &mut Xmp| xmp.properties.retain(|p| !long.contains(p));
    // Those segments stay as they are, or what they say goes into the one.
    let stays = same && !redact.any();
    match stays {
        true => shorten(&mut xmp),
        false => _ = xmp.remove(ns::XMP_NOTE, "HasExtendedXMP"),
    }
    let mut head = vec![0xFF, 0xD8];
    let mut packet = xmp.to_packet()?;
    if redact.any() && same && packet.len() > LONGEST_PACKET {
        shorten(&mut xmp);
        packet = xmp.to_packet()?;
    }
    let packet = (!main.is_empty() || !xmp.properties.is_empty()).then_some(packet);
    // After EXIF, which must come first, and any JFIF before it.
    let mut place = segments
        .iter()
        .take_while(|s| {
            let exif = s.marker == APP1 && bytes[s.start..s.end].starts_with(jpeg_file::EXIF);
            s.marker == 0xE0 || exif
        })
        .count();
    let mut directory = None;
    for s in &segments {
        if place == 0
            && let Some(packet) = &packet
        {
            add(&mut head, APP1, &[jpeg_file::XMP, packet.as_bytes()])?;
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
                let new = match altered.is_empty() && !redact.any() {
                    true => exif.to_vec(),
                    false => {
                        let mut patch = Patch::new(exif)?;
                        if redact.any() {
                            redact_tiff(&mut patch, redact, false)?;
                        }
                        sync(&mut patch, &altered)?;
                        patch.bytes
                    }
                };
                add(&mut head, APP1, &[jpeg_file::EXIF, &new])?;
            }
            APP13 if body.starts_with(jpeg_file::PHOTOSHOP) => {
                let new = blocks(&body[jpeg_file::PHOTOSHOP.len()..], &altered, redact);
                if !new.is_empty() {
                    add(&mut head, APP13, &[jpeg_file::PHOTOSHOP, &new])?;
                }
            }
            _ if redact.any() && !is_harmless(s, body) => {}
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
    let mut at = scan;
    let mut end = bytes.len();
    if redact.any() {
        // Other pictures and films follow in some files, with metadata of their own.
        let (later, last) =
            jpeg_file::after_scan(bytes).ok_or_else(|| unsafe_to("JPEG has no end"))?;
        end = last;
        for s in later {
            if !is_harmless(&s, &bytes[s.start..s.end]) {
                out.extend_from_slice(&bytes[at..s.start - 4]);
                at = s.end;
            }
        }
    }
    out.extend_from_slice(&bytes[at..end]);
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
