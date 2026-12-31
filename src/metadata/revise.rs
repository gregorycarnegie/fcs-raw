//! What a changed copy says of when and where its photo was taken, and what becomes of its Content
//! Credentials.

use super::editorial::{FieldValue, same_date};
use super::update::{Altered, Redact, updated_with};
use super::xmp::{Property, Xmp, ns};
use super::{Direction, Field, Gps, Metadata, Moment, Origin, Value, credentials, read};
use crate::inspect::GPS_IFD;
use crate::tiff::tags::EXIF_IFD;
use crate::{Error, Result};
use std::str::FromStr;

/// What to do with the time a photo was taken at.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum TimeChange {
    /// Leave it.
    #[default]
    Keep,
    /// Move it by so many seconds, later or, with a minus, earlier: for a clock that was wrong, over
    /// as many photos as it took. Fractions of a second stay.
    Shift(i64),
    /// Set it. An offset from UTC or a fraction that this has none of is taken out.
    Set(Moment),
    /// Take it out.
    Clear,
}

/// What to do with where a photo was taken.
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub enum GpsChange {
    /// Leave it.
    #[default]
    Keep,
    /// Set it: what this does not say is taken out. For a change to a part of it, start from
    /// [`Metadata::gps`]. What else the file says, such as how fast the camera moved, stays only
    /// if the place does.
    Set(Gps),
    /// Take it out, all of it.
    Clear,
}

/// What to do with a file's Content Credentials (C2PA): a signed account of what was done to the
/// picture. It is of the file as it was signed, so no changed copy agrees with it any more, and only
/// who holds a key can sign another.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum CredentialsChange {
    /// Refuse to change a file that has them.
    #[default]
    Refuse,
    /// Leave them out of the copy.
    Remove,
    /// Take them along. Whoever checks them is told that the file was changed after it was signed.
    Keep,
}

/// A change to a copy of a file, beyond what [`updated`](super::updated) takes: when and where the
/// photo was taken too. EXIF, XMP and IPTC say the same afterwards. The maker note is left as it
/// is, with any time of its own, and so are the pictures inside the file.
///
/// ```no_run
/// use fcs_raw::metadata::{TimeChange, Update};
///
/// // The camera's clock was an hour behind, and set to Berlin's summer time.
/// let mut update = Update::default();
/// update.time = TimeChange::Shift(3600);
/// update.offset = Some(120);
/// let copy = update.apply(&std::fs::read("photo.jpg")?, |_| Ok(()))?;
/// std::fs::write("photo-2.jpg", copy)?;
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct Update {
    /// When it was taken, and digitized where that is the same or the change is a shift.
    pub time: TimeChange,
    /// How many minutes the clock was ahead of UTC, to be said with the time. `None` leaves that
    /// as [`Update::time`] does.
    pub offset: Option<i32>,
    /// Where it was taken.
    pub gps: GpsChange,
    /// What becomes of Content Credentials.
    pub credentials: CredentialsChange,
    /// What to leave out. Anything to leave out takes the Content Credentials with it.
    pub redact: Redact,
}

/// A tag to be changed: in which directory (the first, or one of its own), its number, and its
/// value or none.
pub(super) type Edit = (Option<u16>, u16, Option<Value>);

/// An [`Update`] as what it does to one file.
#[derive(Default)]
pub(super) struct Revision {
    /// In EXIF.
    pub tags: Vec<Edit>,
    /// Whether the GPS directory goes, before any of its tags are set.
    pub no_gps: bool,
    /// In XMP.
    pub xmp: Vec<(&'static str, &'static str, Option<String>)>,
    /// In legacy records.
    pub said: Altered,
    /// Whether Content Credentials go.
    pub unsigned: bool,
}

impl Revision {
    /// Whether it changes nothing of EXIF.
    pub fn is_empty(&self) -> bool {
        self.tags.is_empty() && !self.no_gps
    }

    /// Whether EXIF must hold something that it may have no room for yet.
    pub fn adds_tags(&self) -> bool {
        self.tags.iter().any(|(_, _, value)| value.is_some())
    }

    pub fn change(&self, xmp: &mut Xmp) {
        for (space, name, value) in &self.xmp {
            match value {
                Some(text) => xmp.set(Property::text(space, name, text)),
                None => {
                    xmp.remove(space, name);
                }
            }
        }
        if self.unsigned {
            // Where a file's credentials are kept, if not in it.
            xmp.remove(credentials::TERMS, credentials::PROVENANCE);
        }
    }
}

impl Update {
    /// A copy of the file `bytes` with these changes, and `change` made to its XMP, as
    /// [`updated`](super::updated) makes one.
    pub fn apply(
        &self,
        bytes: &[u8],
        change: impl FnOnce(&mut Xmp) -> Result<()>,
    ) -> Result<Vec<u8>> {
        updated_with(bytes, change, self)
    }

    /// What this does to the file `bytes`.
    pub(super) fn revision(&self, bytes: &[u8]) -> Result<Revision> {
        let mut out = Revision::default();
        if credentials(bytes).is_some() && !self.redact.location && !self.redact.identifiers {
            match self.credentials {
                CredentialsChange::Refuse => {
                    return Err(Error::Unsupported(
                        "the file has Content Credentials, which a changed copy would not agree \
                         with: remove them, keep them or use a sidecar"
                            .into(),
                    ));
                }
                CredentialsChange::Remove => out.unsigned = true,
                CredentialsChange::Keep => {}
            }
        }
        if self.time == TimeChange::Keep && self.offset.is_none() && self.gps == GpsChange::Keep {
            return Ok(out);
        }
        let now = read(bytes)?;
        self.clock(&now, &mut out)?;
        match &self.gps {
            GpsChange::Keep => {}
            GpsChange::Set(gps) => placed(now.gps.as_ref(), gps, &mut out)?,
            GpsChange::Clear => out.no_gps = true,
        }
        if self.gps != GpsChange::Keep
            && let Some(xmp) = &now.xmp
        {
            let gps = match &self.gps {
                GpsChange::Set(gps) => gps.clone(),
                _ => Gps::default(),
            };
            place_xmp(xmp, &gps, &mut out);
        }
        Ok(out)
    }

    fn clock(&self, now: &Metadata, out: &mut Revision) -> Result<()> {
        if self.offset.is_some_and(|o| o.abs() >= 24 * 60) {
            return Err(wrong("an offset from UTC is of less than a day"));
        }
        // A time as it is to be, if it is to be another.
        let after = |old: &Moment| -> Result<Option<Moment>> {
            let mut new = match &self.time {
                TimeChange::Keep => old.clone(),
                TimeChange::Shift(by) => old.shifted(*by)?,
                TimeChange::Set(new) => new.clone(),
                TimeChange::Clear => return Ok(None),
            };
            new.offset = self.offset.or(new.offset);
            // It may have come from outside.
            Moment::from_str(&new.to_string()).map(Some)
        };
        if self.time == TimeChange::Keep && self.offset.is_none() {
            return Ok(());
        }
        let each = matches!(self.time, TimeChange::Keep | TimeChange::Shift(_));
        let unknown = Moment::from_str("1970-01-01T00:00:00")?;
        let same = |m: &Moment| now.taken.as_ref().is_none_or(|t| t.local == m.local);
        for (old, tags, taken) in [
            (&now.taken, [0x9003, 0x9291, 0x9011], true),
            (&now.digitized, [0x9004, 0x9292, 0x9012], false),
        ] {
            let new = match old {
                // There is nothing to move.
                None if each || !taken => continue,
                // Digitized another day, as film is.
                Some(old) if !each && !taken && !same(old) => continue,
                old => after(old.as_ref().unwrap_or(&unknown))?,
            };
            let text = |t: String| Value::Ascii((t + "\0").into_bytes());
            let date = new.as_ref().map(|m| {
                let (day, time) = m.local.split_once('T').unwrap_or((&m.local, "00:00:00"));
                text(format!("{} {time}", day.replace('-', ":")))
            });
            let fraction = new.as_ref().and_then(|m| m.subsecond.clone()).map(text);
            let zone = new.as_ref().and_then(|m| m.offset).map(zone).map(text);
            for (tag, value) in tags.into_iter().zip([date, fraction, zone]) {
                out.tags.push((Some(EXIF_IFD), tag, value.clone()));
                // Where TIFF/EP has them: changed if there, never put there.
                if now
                    .tags
                    .iter()
                    .any(|t| t.directory == "IFD0" && t.id == u32::from(tag))
                {
                    out.tags.push((None, tag, value));
                }
            }
            if taken {
                // TIFF/EP's whole hours: the tag above says it now.
                out.tags.push((Some(EXIF_IFD), 0x882A, None));
                out.tags.push((None, 0x882A, None));
            }
        }

        // What XMP says otherwise than EXIF stays its own, but for EXIF's own names in it.
        let agrees = |text: &str| {
            let old = [&now.taken, &now.digitized].into_iter().flatten();
            old.map(ToString::to_string).any(|o| same_date(&o, text))
        };
        for (space, name) in [
            (ns::EXIF, "DateTimeOriginal"),
            (ns::EXIF, "DateTimeDigitized"),
            (ns::XMP, "CreateDate"),
            (ns::PHOTOSHOP, "DateCreated"),
        ] {
            let text = now.xmp.as_ref().and_then(|x| x.text(space, name));
            let Some(text) = text.filter(|t| space == ns::EXIF || agrees(t)) else {
                continue;
            };
            let new = match (Moment::from_str(text), each) {
                (Ok(old), _) => after(&old)?,
                // A day alone cannot be moved by hours.
                (Err(_), true) => continue,
                (Err(_), false) => after(&unknown)?,
            };
            out.xmp.push((space, name, new.map(|m| m.to_string())));
        }
        let legacy = now.sources.iter().find(|(o, _)| *o == Origin::Iptc);
        let legacy = legacy.and_then(|(_, e)| e.text(Field::Created));
        if legacy.is_some_and(agrees) {
            let new = after(now.taken.as_ref().unwrap_or(&unknown))?;
            let new = new.map(|m| FieldValue::from(m.to_string()));
            out.said.push((Field::Created, new));
        }
        Ok(())
    }
}

fn wrong(what: &str) -> Error {
    Error::Inconsistent(what.into())
}

/// `+01:00`, as EXIF and XMP write an offset.
fn zone(minutes: i32) -> String {
    let sign = if minutes < 0 { '-' } else { '+' };
    let minutes = minutes.unsigned_abs();
    format!("{sign}{:02}:{:02}", minutes / 60, minutes % 60)
}

/// `v` as a fraction with `below` under it, for the positive numbers GPS has.
fn part(v: f64, below: u32) -> (u32, u32) {
    ((v * f64::from(below)).round() as u32, below)
}

/// Degrees as EXIF has them: whole ones, minutes, and seconds to a ten-thousandth, which is 3 mm.
pub(super) fn degrees(angle: f64) -> Value {
    let parts = (angle.abs() * 36e6).round() as u64;
    let (seconds, minutes) = (parts % 600_000, parts / 600_000);
    Value::Rational(vec![
        ((minutes / 60) as u32, 1),
        ((minutes % 60) as u32, 1),
        (seconds as u32, 10_000),
    ])
}

/// The GPS tags that say what [`Gps`] does, and the version that every directory of them has.
const GPS_TAGS: [u16; 12] = [0, 1, 2, 3, 4, 5, 6, 7, 9, 0x10, 0x11, 0x1D];

/// Has EXIF say `new` where it said `old`.
pub(super) fn placed(old: Option<&Gps>, new: &Gps, out: &mut Revision) -> Result<()> {
    let within = |v: Option<f64>, most: f64| v.is_none_or(|v| v.abs() <= most);
    if !within(new.latitude, 90.0) || !within(new.longitude, 180.0) {
        return Err(wrong("a place is of up to 90 degrees north and 180 east"));
    }
    if new.latitude.is_some() != new.longitude.is_some() {
        return Err(wrong("a place has a latitude and a longitude"));
    }
    if !within(new.altitude, 4e6) {
        return Err(wrong("an altitude is in metres"));
    }
    let turn = |d: Direction| (0.0..=360.0).contains(&d.degrees);
    if !new.direction.is_none_or(turn) {
        return Err(wrong("a direction is of 0 to 360 degrees"));
    }
    let clock = match (&new.date, &new.time) {
        (Some(date), time) => {
            let time = time.as_deref().unwrap_or("00:00:00");
            Some(Moment::from_str(&format!("{date}T{time}"))?)
        }
        (None, Some(_)) => return Err(wrong("a time in UTC is of a date")),
        (None, None) => None,
    };
    let near = |a: Option<f64>, b: Option<f64>| match (a, b) {
        (Some(a), Some(b)) => (a - b).abs() < 1e-5,
        (a, b) => a.is_none() && b.is_none(),
    };
    let stays =
        old.is_some_and(|o| near(o.latitude, new.latitude) && near(o.longitude, new.longitude));
    out.no_gps = !stays;

    let letter = |c: char| Value::Ascii(vec![c as u8, 0]);
    let side =
        |v: Option<f64>, letters: [char; 2]| v.map(|v| letter(letters[usize::from(v < 0.0)]));
    let mut values = [const { None }; 12];
    values[0] = Some(Value::Byte(vec![2, 3, 0, 0]));
    values[1] = side(new.latitude, ['N', 'S']);
    values[2] = new.latitude.map(degrees);
    values[3] = side(new.longitude, ['E', 'W']);
    values[4] = new.longitude.map(degrees);
    values[5] = new.altitude.map(|v| Value::Byte(vec![u8::from(v < 0.0)]));
    values[6] = new
        .altitude
        .map(|v| Value::Rational(vec![part(v.abs(), 1000)]));
    if let (Some(clock), true) = (&clock, new.time.is_some()) {
        let whole = |at: usize| clock.local.get(at..at + 2).and_then(|t| t.parse().ok());
        let second = f64::from(whole(17).unwrap_or(0u32));
        let fraction = clock.subsecond.as_deref().unwrap_or("0");
        let fraction: f64 = format!("0.{fraction}").parse().unwrap_or(0.0);
        values[7] = Some(Value::Rational(vec![
            (whole(11).unwrap_or(0), 1),
            (whole(14).unwrap_or(0), 1),
            part(second + fraction, 1000),
        ]));
    }
    values[8] = new.fix.map(|fix| letter(if fix { 'A' } else { 'V' }));
    let north = new.direction.and_then(|d| d.magnetic);
    values[9] = north.map(|m| letter(if m { 'M' } else { 'T' }));
    values[10] = new
        .direction
        .map(|d| Value::Rational(vec![part(d.degrees, 100)]));
    values[11] = clock.map(|c| {
        let day = c.local.split('T').next().unwrap_or_default();
        Value::Ascii((day.replace('-', ":") + "\0").into_bytes())
    });
    let edits = GPS_TAGS.into_iter().zip(values);
    out.tags
        .extend(edits.map(|(tag, value)| (Some(GPS_IFD), tag, value)));
    Ok(())
}

/// Has XMP that says where the photo was taken in EXIF's words say `gps`.
fn place_xmp(xmp: &Xmp, gps: &Gps, out: &mut Revision) {
    const NAMES: [&str; 32] = [
        "GPSVersionID",
        "GPSLatitude",
        "GPSLongitude",
        "GPSAltitudeRef",
        "GPSAltitude",
        "GPSTimeStamp",
        "GPSSatellites",
        "GPSStatus",
        "GPSMeasureMode",
        "GPSDOP",
        "GPSSpeedRef",
        "GPSSpeed",
        "GPSTrackRef",
        "GPSTrack",
        "GPSImgDirectionRef",
        "GPSImgDirection",
        "GPSMapDatum",
        "GPSDestLatitude",
        "GPSDestLongitude",
        "GPSDestBearingRef",
        "GPSDestBearing",
        "GPSDestDistanceRef",
        "GPSDestDistance",
        "GPSProcessingMethod",
        "GPSAreaInformation",
        "GPSDifferential",
        "GPSHPositioningError",
        "GPSLatitudeRef",
        "GPSLongitudeRef",
        "GPSDateStamp",
        "GPSDestLatitudeRef",
        "GPSDestLongitudeRef",
    ];
    let had: Vec<_> = NAMES
        .into_iter()
        .filter(|n| xmp.get(ns::EXIF, n).is_some())
        .collect();
    if had.is_empty() {
        return;
    }
    let mut put = |name, text| out.xmp.push((ns::EXIF, name, text));
    had.into_iter().for_each(|name| put(name, None));
    let coordinate = super::editorial::coordinate;
    let mut set = |name, text: Option<String>| {
        if text.is_some() {
            put(name, text);
        }
    };
    set(
        "GPSLatitude",
        gps.latitude.map(|v| coordinate(v, ['N', 'S'])),
    );
    set(
        "GPSLongitude",
        gps.longitude.map(|v| coordinate(v, ['E', 'W'])),
    );
    let rational = |v: f64, below| {
        let (a, b) = part(v, below);
        format!("{a}/{b}")
    };
    set("GPSAltitude", gps.altitude.map(|v| rational(v.abs(), 1000)));
    let below = gps.altitude.map(|v| u8::from(v < 0.0).to_string());
    set("GPSAltitudeRef", below);
    let clock = gps.date.as_ref().zip(gps.time.as_ref());
    set("GPSTimeStamp", clock.map(|(d, t)| format!("{d}T{t}Z")));
    set(
        "GPSImgDirection",
        gps.direction.map(|d| rational(d.degrees, 100)),
    );
    let north = gps.direction.and_then(|d| d.magnetic);
    let north = north.map(|m| if m { "M" } else { "T" }.to_owned());
    set("GPSImgDirectionRef", north);
}

/// Days from 1970 to the day `day` of `month` in `year`, by the Gregorian calendar throughout.
fn days(year: i64, month: i64, day: i64) -> i64 {
    // Years begin in March, so that a leap day is the last.
    let (year, month) = if month > 2 {
        (year, month - 3)
    } else {
        (year - 1, month + 9)
    };
    year * 365 + year.div_euclid(4) - year.div_euclid(100)
        + year.div_euclid(400)
        + (153 * month + 2) / 5
        + day
        - 719_469
}

/// The year, month and day so many days from 1970: the way back from [`days`].
fn day(after: i64) -> (i64, i64, i64) {
    // Within a year of it, and then on it.
    let mut year = 1970 + after.div_euclid(if after < 0 { 365 } else { 366 });
    while days(year + 1, 1, 1) <= after {
        year += 1;
    }
    let mut month = 1;
    while month < 12 && days(year, month + 1, 1) <= after {
        month += 1;
    }
    (year, month, after - days(year, month, 1) + 1)
}

impl Moment {
    /// This by so many `seconds` later, over the ends of days, months and years. An error is for one
    /// that comes to lie outside the years 1 to 9999.
    pub fn shifted(&self, seconds: i64) -> Result<Self> {
        let bad = || wrong("a time cannot be moved to before the year 1 or past 9999");
        let numbers: Vec<i64> = self
            .local
            .split(['-', 'T', ':'])
            .map_while(|n| n.parse().ok())
            .collect();
        let &[year, month, date, hour, minute, second] = numbers.as_slice() else {
            return Err(wrong("a time is written as 2026-12-31T23:59:59"));
        };
        let all = days(year, month, date) * 86400 + hour * 3600 + minute * 60 + second;
        let all = all.checked_add(seconds).ok_or_else(bad)?;
        let limits = days(1, 1, 1) * 86400..days(10_000, 1, 1) * 86400;
        if !limits.contains(&all) {
            return Err(bad());
        }
        let (year, month, date) = day(all.div_euclid(86400));
        let rest = all.rem_euclid(86400);
        let (hour, minute, second) = (rest / 3600, rest / 60 % 60, rest % 60);
        let local = format!("{year:04}-{month:02}-{date:02}T{hour:02}:{minute:02}:{second:02}");
        Ok(Self {
            local,
            ..self.clone()
        })
    }
}

/// From what [`Moment`]'s `Display` writes: `2026-12-31T23:59:59`, with a fraction and an offset
/// from UTC or without.
impl FromStr for Moment {
    type Err = Error;

    fn from_str(text: &str) -> Result<Self> {
        let bad = || {
            Error::Inconsistent(format!(
                "{text:?} is not a time such as 2026-12-31T23:59:59.25+01:00"
            ))
        };
        let (local, mut rest) = text.trim().split_at_checked(19).ok_or_else(bad)?;
        let shape = local.bytes().zip(b"0000-00-00T00:00:00");
        let digits = shape.clone().all(|(b, s)| match s {
            b'0' => b.is_ascii_digit(),
            _ => b == *s,
        });
        let number = |at: std::ops::Range<usize>| local[at].parse::<i64>().unwrap_or(0);
        if !digits {
            return Err(bad());
        }
        let [year, month, date] = [number(0..4), number(5..7), number(8..10)];
        let [hour, minute, second] = [number(11..13), number(14..16), number(17..19)];
        // A day the month does not have comes back as another.
        let real = (1..=12).contains(&month) && day(days(year, month, date)) == (year, month, date);
        // A leap second is the clock's 60.
        if !(real && year > 0 && hour < 24 && minute < 60 && second <= 60) {
            return Err(bad());
        }
        let mut subsecond = None;
        if let Some(after) = rest.strip_prefix('.') {
            let end = after
                .find(|c: char| !c.is_ascii_digit())
                .unwrap_or(after.len());
            if end == 0 {
                return Err(bad());
            }
            subsecond = Some(after[..end].to_owned());
            rest = &after[end..];
        }
        let offset = match rest {
            "" => None,
            rest => Some(super::photo::minutes(rest).ok_or_else(bad)?),
        };
        Ok(Self {
            local: local.to_owned(),
            subsecond,
            offset,
        })
    }
}

#[cfg(test)]
#[cfg(feature = "metadata")]
pub(super) mod tests;
