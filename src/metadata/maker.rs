//! What makers' notes say, in one form whoever made the camera.

mod keys;
mod lenses;
#[cfg(test)]
#[cfg(feature = "metadata")]
pub(in crate::metadata) mod tests;

use super::tags::{CANON_STATE, Directory, Role, Vendor, latin};
use super::{Fields, words};
use crate::LensProfile;
use crate::tiff::{Tiff, reads};
use std::fmt;

/// What only a camera's maker note says. The makers publish none of it, so each field was
/// checked on sample files: `docs/METADATA.md` lists which cameras for what.
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct CameraNotes {
    /// Whose note it is; `None` for a file without one, or with one this crate cannot read.
    pub vendor: Option<Vendor>,
    /// The version of the camera's own program.
    pub firmware: Option<String>,
    /// How many photos the camera has taken, by its count, those by electronic shutter among
    /// them where it counts those.
    pub shutter_count: Option<u32>,
    /// How many of those its mechanical shutter made, where it counts them apart.
    pub mechanical_count: Option<u32>,
    /// The number the maker gives the lens.
    pub lens_id: Option<LensId>,
    /// How and where the camera focused.
    pub focus: Focus,
    /// The look the photographer chose for the camera's own pictures: Canon's picture style,
    /// Nikon's picture control, Sony's creative style or look, Fujifilm's film simulation.
    pub style: Option<Style>,
    /// What the camera did to hold highlights or lift shadows, which may have cost exposure.
    pub tone: Vec<ToneSetting>,
    /// The lens corrections stored for whoever develops the raw image.
    pub correction: Correction,
}

/// How and where a camera focused.
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct Focus {
    /// When it focuses.
    pub mode: Option<FocusMode>,
    /// The areas in focus or, on a camera that does not say, those chosen to focus with. Empty
    /// where the note does not place them.
    pub areas: Vec<FocusArea>,
    /// The first of the points used, by the maker's own numbers, where the note does not say
    /// where in the picture they are.
    pub point: Option<u16>,
}

/// When a camera focuses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum FocusMode {
    /// Once, then it holds: AF-S, One-shot.
    Single,
    /// All the time: AF-C, AI Servo.
    Continuous,
    /// The camera chooses between those: AF-A, AI Focus.
    Automatic,
    /// Once, and the photographer turns the ring from there: DMF.
    Direct,
    /// The photographer does.
    Manual,
}

/// A part of the picture as it is stored, before it is turned upright: 0 is its left or top
/// edge and 1 its right or bottom one.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct FocusArea {
    /// Its middle, across.
    pub x: f64,
    /// Its middle, down.
    pub y: f64,
    /// Its width; 0 where only its middle is known.
    pub width: f64,
    /// Its height; 0 where only its middle is known.
    pub height: f64,
    /// Whether it was in focus; `None` where the camera does not say.
    pub in_focus: Option<bool>,
}

/// Whose numbers a [`LensId`] is one of.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum LensSystem {
    /// Canon's EF, EF-S, EF-M and RF.
    Canon,
    /// Nikon's F: eight bytes, of the lens's chip and its type.
    NikonF,
    /// Nikon's Z.
    NikonZ,
    /// Sony's E.
    SonyE,
    /// Minolta's and Sony's A.
    SonyA,
    /// Four Thirds and Micro Four Thirds: maker, model and variant.
    FourThirds,
    /// Pentax's K and 645: series and model.
    Pentax,
    /// Sigma's.
    Sigma,
}

/// A lens by its maker's number for it. Different lenses can share one, most of all those of
/// other makers.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct LensId {
    /// Whose number it is.
    pub system: LensSystem,
    /// The number, or its parts in turn.
    pub numbers: Vec<u32>,
}

impl LensId {
    /// The names cameras have written beside this number in the files this crate is checked on, or
    /// where they wrote none the one that ExifTool lists, if a file's focal length is one of that
    /// lens's: more than one where lenses share it, and none where it was not seen. That one name was
    /// seen does not mean that no other lens has the number; [`Shot::lens`](crate::Shot::lens),
    /// where a file has it, is the surer of the two.
    pub fn names(&self) -> &'static [&'static str] {
        let mut known = lenses::NAMES.iter().chain(&lenses::LISTED);
        let found = known.find(|(system, numbers, _)| {
            *system == self.system && *numbers == self.numbers.as_slice()
        });
        found.map_or(&[], |(_, _, names)| names)
    }
}

/// The number's parts, by themselves.
impl fmt::Display for LensId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let hex = self.system == LensSystem::NikonF;
        for (i, n) in self.numbers.iter().enumerate() {
            let space = if i > 0 { " " } else { "" };
            match hex {
                true => write!(f, "{space}{n:02X}")?,
                false => write!(f, "{space}{n}")?,
            }
        }
        Ok(())
    }
}

/// A camera's named look.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Style {
    /// Its name: the camera's own where the note has it, else the one its maker sells it by.
    /// `None` for a number that is not known.
    pub name: Option<String>,
    /// Its number, where the note has one.
    pub number: Option<u32>,
}

/// How strongly a camera did something.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Level {
    /// Not at all.
    Off,
    /// As the camera saw fit.
    Auto,
    /// Yes, without saying how much.
    On,
    /// The least.
    Low,
    /// The middle setting.
    Standard,
    /// The most, or the most but for the extra ones.
    High,
    /// One of Sony's levels, from 1, or of Nikon's above high.
    Step(u8),
    /// A number whose meaning is not known.
    Other(u32),
}

/// One thing a camera did to hold highlights or lift shadows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ToneSetting {
    /// Nikon's Active D-Lighting.
    ActiveDLighting(Level),
    /// Sony's Dynamic Range Optimizer.
    DynamicRangeOptimizer(Level),
    /// Canon's Highlight Tone Priority: the raw image is a stop darker.
    HighlightTonePriority(Level),
    /// Canon's Auto Lighting Optimizer.
    AutoLightingOptimizer(Level),
    /// Fujifilm's dynamic range in percent: at 200 the raw image is a stop darker, at 400 two.
    DynamicRange(u16),
    /// Fujifilm's Dynamic Range Priority.
    DynamicRangePriority(Level),
    /// Pentax's highlight correction.
    HighlightCorrection(Level),
    /// Panasonic's Intelligent D-Range.
    IntelligentDRange(Level),
    /// Olympus's gradation: on for high or low key, off for normal.
    Gradation(Level),
}

/// What a lens does to the raw image, as the camera stores it for a raw developer. Each table is
/// of pairs: a distance from the picture's centre, where 1 is its corner, and a value there.
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct Correction {
    /// How many times farther from the centre than it should be the lens puts green.
    pub distortion: Vec<(f64, f64)>,
    /// How many times farther than green it puts red.
    pub red: Vec<(f64, f64)>,
    /// How many times farther than green it puts blue.
    pub blue: Vec<(f64, f64)>,
    /// The part of the light that is left.
    pub vignetting: Vec<(f64, f64)>,
}

impl Correction {
    /// Whether the file holds none.
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// These as a lens profile, which [`Editor`](crate::edit::Editor) can apply; `None` where the
    /// file holds none, or numbers that are no lens's.
    pub fn profile(&self, name: &str) -> Option<LensProfile> {
        const STEPS: usize = 64;
        let resampled = |table: &[(f64, f64)]| -> Vec<f64> {
            let at = |r: f64| {
                let next = table.partition_point(|p| p.0 < r);
                match (next.checked_sub(1).map(|i| table[i]), table.get(next)) {
                    (Some(a), Some(b)) => a.1 + (b.1 - a.1) * (r - a.0) / (b.0 - a.0),
                    // Held to its ends.
                    (Some(end), None) | (None, Some(&end)) => end.1,
                    (None, None) => 1.0,
                }
            };
            (0..=STEPS).map(|i| at(i as f64 / STEPS as f64)).collect()
        };
        let green = resampled(&self.distortion);
        let bent = [&self.red, &Vec::new(), &self.blue].map(|side| {
            let side = resampled(side);
            let both = green.iter().zip(side).map(|(g, s)| (g * s) as f32);
            both.collect::<Vec<_>>()
        });
        let placed = !self.distortion.is_empty() || !self.red.is_empty();
        let light = resampled(&self.vignetting);
        let profile = LensProfile {
            name: name.to_owned(),
            distortion: placed.then_some(bent),
            vignetting: (!self.vignetting.is_empty())
                .then(|| light.into_iter().map(|v| v as f32).collect()),
        };
        (!self.is_empty() && profile.is_usable()).then_some(profile)
    }
}

/// Reads the maker note among `fields`' directories.
pub(crate) fn read(fields: &Fields) -> CameraNotes {
    let mut notes = CameraNotes {
        correction: correction(fields),
        ..CameraNotes::default()
    };
    let note = fields.0.iter().find_map(|d| match d.role {
        Role::Maker(vendor) => Some((vendor, d)),
        _ => None,
    });
    let Some((vendor, directory)) = note else {
        return notes;
    };
    notes.vendor = Some(vendor);
    let note = Note {
        fields,
        directory,
        vendor,
    };
    match vendor {
        Vendor::Canon => note.canon(&mut notes),
        Vendor::Nikon => note.nikon(&mut notes),
        Vendor::Sony => note.sony(&mut notes),
        Vendor::Fujifilm => note.fujifilm(&mut notes),
        Vendor::Olympus => note.olympus(&mut notes),
        Vendor::Panasonic => note.panasonic(&mut notes),
        Vendor::Pentax => note.pentax(&mut notes),
        Vendor::Sigma => {
            // Most models' is a text, in hexadecimal.
            let text = note.text(0x27);
            let number = text.map(|t| u32::from_str_radix(t.trim(), 16).ok());
            let number = number.unwrap_or_else(|| note.uint(0x27));
            let known = number.filter(|&n| n != 0 && n != 0xFFFF);
            notes.lens_id = lens(LensSystem::Sigma, known);
            notes.firmware = note.text(0x17);
        }
        Vendor::Minolta => {
            let known = note
                .uint(0x010C)
                .filter(|&n| !matches!(n, 0xFFFF | u32::MAX));
            notes.lens_id = lens(LensSystem::SonyA, known);
        }
        _ => {}
    }
    notes
}

fn lens(system: LensSystem, number: Option<u32>) -> Option<LensId> {
    number.map(|n| LensId {
        system,
        numbers: vec![n],
    })
}

/// The name `number` has in `names`.
fn style(number: Option<u32>, names: &[(u32, &str)]) -> Option<Style> {
    let number = number?;
    let name = names.iter().find(|n| n.0 == number);
    Some(Style {
        name: name.map(|n| n.1.to_owned()),
        number: Some(number),
    })
}

/// The first of `levels` to have the number, or else [`Level::Other`].
fn level(number: u32, levels: &[(u32, Level)]) -> Level {
    let found = levels.iter().find(|l| l.0 == number);
    found.map_or(Level::Other(number), |l| l.1)
}

/// A maker note's own directory.
struct Note<'a> {
    fields: &'a Fields<'a>,
    directory: &'a Directory<'a>,
    vendor: Vendor,
}

impl<'a> Note<'a> {
    fn bytes(&self, tag: u16) -> Option<&'a [u8]> {
        let d = self.directory;
        d.tiff.bytes_of(&d.ifd, tag).ok()?
    }

    fn text(&self, tag: u16) -> Option<String> {
        words(self.bytes(tag)?)
    }

    fn numbers(&self, tag: u16) -> Option<Vec<f64>> {
        self.directory.tiff.get(&self.directory.ifd, tag).ok()?
    }

    fn uint(&self, tag: u16) -> Option<u32> {
        self.numbers(tag)?.first().map(|&v| v as u32)
    }

    /// `n` shorts in the note's byte order from `at` in `data`.
    fn shorts(&self, data: &[u8], at: usize, n: usize) -> Option<Vec<u16>> {
        let words = reads::words(data, at, 2, n, self.directory.tiff.little)?;
        Some(words.into_iter().map(|v| v as u16).collect())
    }

    /// A tag of one of the directories in the note.
    fn sub(&self, directory: u16, tag: u16) -> Option<Vec<f64>> {
        self.fields
            .numbers(Role::MakerSub(self.vendor, directory), tag)
    }

    fn canon(&self, notes: &mut CameraNotes) {
        const STYLES: [(u32, &str); 18] = [
            (0x01, "Standard"),
            (0x02, "Portrait"),
            (0x21, "User Defined 1"),
            (0x22, "User Defined 2"),
            (0x23, "User Defined 3"),
            (0x41, "Downloaded 1"),
            (0x42, "Downloaded 2"),
            (0x43, "Downloaded 3"),
            (0x81, "Standard"),
            (0x82, "Portrait"),
            (0x83, "Landscape"),
            (0x84, "Neutral"),
            (0x85, "Faithful"),
            (0x86, "Monochrome"),
            (0x87, "Auto"),
            (0x88, "Fine Detail"),
            (0x03, "High Saturation"),
            (0x05, "Low Saturation"),
        ];
        notes.firmware = self.text(0x07).map(|t| {
            let t = t.trim_start_matches("Firmware").trim_start();
            t.trim_start_matches("Version").trim().to_owned()
        });
        let settings = self.numbers(0x01).unwrap_or_default();
        let setting = |i: usize| settings.get(i).map(|&v| v as i32 as u16);
        notes.lens_id = lens(
            LensSystem::Canon,
            // 65535 is what the camera cannot tell.
            setting(22)
                .filter(|&v| v != 0 && v != 0xFFFF)
                .map(u32::from),
        );
        notes.focus.mode = setting(7).and_then(|v| {
            Some(match v {
                0 | 4 | 256 => FocusMode::Single,
                1 | 5 | 257 | 519 => FocusMode::Continuous,
                2 | 258 => FocusMode::Automatic,
                3 | 6 => FocusMode::Manual,
                _ => return None,
            })
        });
        let own = self.numbers(0xA0).and_then(|v| v.get(10).copied());
        let own = own
            .map(|v| v as u32)
            .filter(|v| !matches!(v, 0 | 0xFF | 0xFFFF));
        notes.style = style(own, &STYLES);
        // Longs after their own length.
        let light = self.numbers(0x4018).unwrap_or_default();
        let light = |i: usize| light.get(i).map(|&v| v as u32);
        notes.tone.extend(light(2).map(|v| {
            let levels = [
                (0, Level::Standard),
                (1, Level::Low),
                (2, Level::High),
                (3, Level::Off),
            ];
            ToneSetting::AutoLightingOptimizer(level(v, &levels))
        }));
        notes.tone.extend(light(3).map(|v| {
            let levels = [(0, Level::Off), (1, Level::On), (2, Level::High)];
            ToneSetting::HighlightTonePriority(level(v, &levels))
        }));
        notes.focus.areas = self.canon_areas().unwrap_or_default();
        notes.shutter_count = self.canon_count();
    }

    /// How many photos the camera had taken, electronic shutter and all.
    fn canon_count(&self) -> Option<u32> {
        let model = self.fields.text(Role::Main, crate::camera::MODEL)?;
        let count = match keys::canon_counter(&model)? {
            keys::Counter::Number => {
                // The first cameras count where others number the file: its upper half first.
                let file = self.numbers(0x93)?;
                (*file.get(1)? as u32) << 16 | *file.get(2)? as u32 & 0xFFFF
            }
            keys::Counter::State(at) => {
                let role = Role::MakerSub(Vendor::Canon, CANON_STATE);
                let state = self.fields.bytes(role, CANON_STATE)?;
                u32::from_le_bytes(*state.get(at..)?.first_chunk()?)
            }
        };
        // Pictures made of several have none of these.
        (!matches!(count, 0 | 0xFFFF | u32::MAX)).then_some(count)
    }

    /// Canon's focus areas: placed from the picture's middle, in units of a picture whose size
    /// comes before them; the bits after them say which were in focus.
    fn canon_areas(&self) -> Option<Vec<FocusArea>> {
        let model = self.fields.text(Role::Main, crate::camera::MODEL)?;
        // The PowerShots count down from the middle, the EOSes up.
        let up = if model.contains("EOS") { -1.0 } else { 1.0 };
        let signed = |v: f64| f64::from(v as i32 as u16 as i16);
        let read = |v: &[f64], head: usize, own_sizes: bool| {
            let n = *v.get(head)? as usize;
            let valid = *v.get(head + 1)? as usize;
            let (w, h) = (*v.get(head + 4)?, *v.get(head + 5)?);
            if !(1..=2048).contains(&n) || w <= 0.0 || h <= 0.0 {
                return None;
            }
            let lists = head + 6;
            let list = |i: usize, k: usize| Some(signed(*v.get(lists + i * n + k)?));
            let bits = if own_sizes {
                lists + 4 * n
            } else {
                lists + 2 + 2 * n
            };
            let mut areas = Vec::new();
            for k in 0..n.min(valid) {
                let (width, height, x, y) = match own_sizes {
                    true => (list(0, k)?, list(1, k)?, list(2, k)?, list(3, k)?),
                    // One size for all.
                    false => {
                        let at = |i: usize| Some(signed(*v.get(lists + 2 + i * n + k)?));
                        (
                            signed(*v.get(lists)?),
                            signed(*v.get(lists + 1)?),
                            at(0)?,
                            at(1)?,
                        )
                    }
                };
                let word = *v.get(bits + k / 16)? as i32 as u16;
                if word >> (k % 16) & 1 != 0 {
                    areas.push(FocusArea {
                        x: 0.5 + x / w,
                        y: 0.5 + up * y / h,
                        width: width.max(0.0) / w,
                        height: height.max(0.0) / h,
                        in_focus: Some(true),
                    });
                }
            }
            Some(areas)
        };
        let new = |tag| self.numbers(tag).filter(|v| v.len() > 8);
        match new(0x26).or_else(|| new(0x3C)) {
            Some(v) => read(&v, 2, true),
            None => read(&self.numbers(0x12)?, 0, false),
        }
    }

    fn nikon(&self, notes: &mut CameraNotes) {
        notes.firmware = None; // only in what is encrypted, by layouts that change with it
        let count = self.uint(0xA7).filter(|&n| n != u32::MAX);
        notes.shutter_count = count;
        notes.mechanical_count = self.uint(0x37).filter(|&n| n != u32::MAX);
        notes.focus.mode = self.text(0x07).and_then(|t| {
            Some(match t.trim().to_ascii_uppercase().as_str() {
                "AF-S" => FocusMode::Single,
                "AF-C" | "AF-F" => FocusMode::Continuous,
                "AF-A" => FocusMode::Automatic,
                "MANUAL" | "MF" => FocusMode::Manual,
                _ => return None,
            })
        });
        notes.lens_id = self.nikon_lens(count);
        let control = self.bytes(0x23).or_else(|| self.bytes(0xBD));
        let name = control.and_then(|c| {
            let at = if c.starts_with(b"03") { 8 } else { 4 };
            words(c.get(at..at + 20)?)
        });
        notes.style = name.map(|name| Style {
            name: Some(name),
            number: None,
        });
        notes.tone.extend(self.uint(0x22).map(|v| {
            let levels = [
                (0, Level::Off),
                (1, Level::Low),
                (3, Level::Standard),
                (5, Level::High),
                (7, Level::Step(1)),
                (8, Level::Step(1)),
                (9, Level::Step(2)),
                (10, Level::Step(3)),
                (11, Level::Step(4)),
                (0xFFFF, Level::Auto),
            ];
            ToneSetting::ActiveDLighting(level(v, &levels))
        }));
        self.nikon_focus(notes);
    }

    /// Nikon's lens: what its chip says, encrypted from version 2 on, with its type.
    fn nikon_lens(&self, count: Option<u32>) -> Option<LensId> {
        let data = self.bytes(0x98)?;
        let version: u32 = latin(data.get(..4)?).parse().ok()?;
        let plain = match version {
            0..200 => data.to_vec(),
            _ => {
                let model = self.fields.text(Role::Main, crate::camera::MODEL)?;
                keys::nikon(data, &model, &latin(self.bytes(0x1D)?), count?)
            }
        };
        // A Z's own numbers; a lens on its adapter still has the old ones.
        if version / 100 == 8 {
            let id = u32::from(*self.shorts(&plain, 48, 1)?.first()?);
            if id != 0 {
                return lens(LensSystem::NikonZ, Some(id));
            }
        }
        let at = match version {
            100 => 6,
            101..=203 => 11,
            204 => 12,
            800..900 => 13,
            _ => return None,
        };
        let chip = plain.get(at..at + 7)?;
        let numbers = chip.iter().map(|&b| b.into()).chain([self.uint(0x83)?]);
        let numbers: Vec<u32> = numbers.collect();
        // All zeros is a lens without a chip.
        numbers[..7].iter().any(|&n| n != 0).then_some(LensId {
            system: LensSystem::NikonF,
            numbers,
        })
    }

    fn nikon_focus(&self, notes: &mut CameraNotes) {
        let Some(info) = self.bytes(0xB7) else {
            // The oldest: its mode, then the point, counted from 0.
            let point = self.bytes(0x88).and_then(|b| b.get(1).copied());
            notes.focus.point = point.map(u16::from);
            return;
        };
        let byte = |at: usize| info.get(at).copied().unwrap_or(0);
        let version = info.get(..2);
        let (place, primary, sharp) = match (version, byte(2)) {
            (Some(b"01"), b'0') if byte(3) == b'0' => (16, 7, 28),
            (Some(b"01"), _) => (70, 68, 82),
            (Some(b"02"), _) => (usize::MAX, 7, usize::MAX),
            (Some(b"03"), _) => (42, 56, usize::MAX),
            (Some(b"04"), _) => (62, usize::MAX, 74),
            _ => return,
        };
        let by_contrast = byte(4) != 0 || matches!(version, Some(b"03" | b"04"));
        // The newest say whether what follows was filled in.
        let filled = !matches!(version, Some(b"03" | b"04")) || byte(7) == 1;
        let area = self
            .shorts(info, place, 6)
            .filter(|_| by_contrast && filled);
        if let Some(&[w, h, x, y, width, height]) = area.as_deref()
            && w > 0
            && h > 0
            && (x, y) != (0, 0)
        {
            let part = |v: u16, of: u16| f64::from(v) / f64::from(of);
            notes.focus.areas = vec![FocusArea {
                x: part(x, w),
                y: part(y, h),
                width: part(width, w),
                height: part(height, h),
                in_focus: info.get(sharp).map(|&v| v == 1),
            }];
        }
        let point = info.get(primary).copied().filter(|&p| p != 0);
        notes.focus.point = point.map(u16::from);
    }

    fn sony(&self, notes: &mut CameraNotes) {
        let model = self
            .fields
            .text(Role::Main, crate::camera::MODEL)
            .unwrap_or_default();
        notes.style = self
            .text(0xB020)
            .filter(|t| t != "None" && t != "Off")
            .map(|name| Style {
                name: Some(name),
                number: None,
            });
        let optimizer = self
            .uint(0xB025)
            .filter(|&v| v != u32::MAX)
            .map(|v| match v {
                0 => Level::Off,
                1 => Level::Standard,
                2 | 3 => Level::Auto,
                8..=12 => Level::Step(v as u8 - 7),
                16..=23 => Level::Step(v as u8 - 15),
                v => Level::Other(v),
            });
        notes
            .tone
            .extend(optimizer.map(ToneSetting::DynamicRangeOptimizer));
        // Older cameras say it in their settings, whose layouts differ, and leave a 0 here.
        let old = self.directory.ifd.has(0x0114);
        let own = self.uint(0xB04E).or_else(|| self.uint(0x201B));
        notes.focus.mode = own.and_then(|v| {
            Some(match v {
                0 if old => return None,
                0 => FocusMode::Manual,
                2 => FocusMode::Single,
                3 | 7 => FocusMode::Continuous,
                4 => FocusMode::Automatic,
                6 => FocusMode::Direct,
                _ => return None,
            })
        });
        // The picture's size, the area's middle, and its size where the camera gives one.
        if let Some(&[w, h, x, y]) = self.numbers(0x2027).as_deref()
            && w > 0.0
            && h > 0.0
            && (x, y) != (0.0, 0.0)
        {
            let frame = self.bytes(0x2037).and_then(|b| self.shorts(b, 0, 3));
            let frame = frame.filter(|f| f[2] != 0);
            let (width, height) = frame.map_or((0, 0), |f| (f[0], f[1]));
            notes.focus.areas = vec![FocusArea {
                x: x / w,
                y: y / h,
                width: f64::from(width) / w,
                height: f64::from(height) / h,
                in_focus: None,
            }];
        }
        let known = |v: &u32| !matches!(*v, 0 | 0xFFFF | u32::MAX);
        // The E-mount's number is in the enciphered part; the plain tag has only the A-mount's.
        let e = self.bytes(0x940C).map(keys::sony).and_then(|d| {
            let id = u32::from(u16::from_le_bytes([*d.get(9)?, *d.get(10)?]));
            matches!(d.get(8), Some(4)).then_some(id).filter(known)
        });
        let e = e.or_else(|| {
            let d = keys::sony(self.bytes(0x9050)?);
            let id = u32::from(u16::from_le_bytes([*d.get(0x107)?, *d.get(0x108)?]));
            matches!(d.get(0x105), Some(2)).then_some(id).filter(known)
        });
        let a = || lens(LensSystem::SonyA, self.uint(0xB027).filter(known));
        notes.lens_id = lens(LensSystem::SonyE, e).or_else(a);
        notes.shutter_count = self.bytes(0x9050).and_then(|b| {
            let at = keys::sony_counter(&model)?;
            let d = keys::sony(b.get(..at + 4)?);
            Some(u32::from_le_bytes(*d.get(at..)?.first_chunk()?))
        });
        notes.shutter_count = notes.shutter_count.or_else(|| self.sony_old_count(&model));
        notes.firmware = self
            .fields
            .text(Role::Main, 0x0131)
            .and_then(|s| Some(s.rsplit_once(" v")?.1.to_owned()));
    }

    /// The count of the DSLRs, and of the first SLTs and NEXes, in what they were set to.
    fn sony_old_count(&self, model: &str) -> Option<u32> {
        let settings = self.bytes(0x20)?;
        let long = |at: usize| Some(u32::from_le_bytes(*settings.get(at..)?.first_chunk()?));
        let count = match settings.len() {
            19154 | 19148 => {
                // The others of this size have something else there.
                let known = ["A230", "A290", "A330", "A380", "A390", "A850"];
                let is = model
                    .strip_prefix("DSLR-")
                    .is_some_and(|m| known.contains(&m));
                // The A900 keeps something else in the top byte.
                match model {
                    "DSLR-A900" => long(2118).map(|n| n & 0xFF_FFFF),
                    _ => is.then(|| long(2118))?,
                }
            }
            20480 => {
                // How many parts there are, their length, and each one's number and place.
                let short = |at: usize| {
                    Some(usize::from(u16::from_le_bytes(
                        *settings.get(at..)?.first_chunk()?,
                    )))
                };
                let mut parts =
                    (0..short(0)?).map_while(|i| Some((short(4 + 4 * i)?, short(6 + 4 * i)?)));
                let (_, at) = parts.find(|p| p.0 == 0x0201)?;
                let first = ["DSLR-A450", "DSLR-A500", "DSLR-A550"].contains(&model);
                long(at + if first { 330 } else { 293 })
            }
            _ => None,
        };
        count.filter(|&n| n != 0 && n != u32::MAX)
    }

    fn fujifilm(&self, notes: &mut CameraNotes) {
        const FILMS: [(u32, &str); 17] = [
            (0x000, "Provia/Standard"),
            (0x100, "Studio Portrait"),
            (0x110, "Studio Portrait Enhanced Saturation"),
            (0x120, "Astia/Soft"),
            (0x130, "Studio Portrait Increased Sharpness"),
            (0x200, "Velvia/Vivid"),
            (0x300, "Studio Portrait Ex"),
            (0x400, "Velvia/Vivid"),
            (0x500, "Pro Neg. Std"),
            (0x501, "Pro Neg. Hi"),
            (0x600, "Classic Chrome"),
            (0x700, "Eterna/Cinema"),
            (0x800, "Classic Neg."),
            (0x900, "Eterna Bleach Bypass"),
            (0xA00, "Nostalgic Neg."),
            (0xB00, "Reala Ace"),
            (0xC00, "Forte Chrome"),
        ];
        // The ones without colour are in the tag for its strength, and leave the other out.
        const GREYS: [(u32, &str); 9] = [
            (0x300, "Monochrome"),
            (0x301, "Monochrome + R Filter"),
            (0x302, "Monochrome + Ye Filter"),
            (0x303, "Monochrome + G Filter"),
            (0x310, "Sepia"),
            (0x500, "Acros"),
            (0x501, "Acros + R Filter"),
            (0x502, "Acros + Ye Filter"),
            (0x503, "Acros + G Filter"),
        ];
        let grey = self
            .uint(0x1003)
            .filter(|v| GREYS.iter().any(|g| g.0 == *v));
        notes.style = style(self.uint(0x1401), &FILMS).or_else(|| style(grey, &GREYS));
        notes.firmware = self
            .fields
            .text(Role::Main, 0x0131)
            .and_then(|s| Some(s.rsplit_once(" Ver")?.1.to_owned()));
        // Its top bit is for something else.
        notes.shutter_count = self.uint(0x1438).map(|n| n & 0x7FFF);
        let settings = self.uint(0x102D);
        notes.focus.mode = match (self.uint(0x1021), settings.map(|v| v & 15)) {
            (Some(1), _) => Some(FocusMode::Manual),
            (Some(0), Some(1)) => Some(FocusMode::Single),
            (Some(0), Some(2)) => Some(FocusMode::Continuous),
            _ => None,
        };
        let size = |tag| self.fields.number(Role::Exif, tag).filter(|v| *v > 0.0);
        if let (Some(w), Some(h), Some(&[x, y])) =
            (size(0xA002), size(0xA003), self.numbers(0x1023).as_deref())
            && notes.focus.mode != Some(FocusMode::Manual)
            && (x, y) != (0.0, 0.0)
        {
            notes.focus.areas = vec![FocusArea {
                x: x / w,
                y: y / h,
                width: 0.0,
                height: 0.0,
                in_focus: None,
            }];
        }
        let percent = self.uint(0x1403).or_else(|| self.uint(0x140B));
        notes
            .tone
            .extend(percent.map(|v| ToneSetting::DynamicRange(v as u16)));
        let strength = |tag| {
            let levels = [(1, Level::Low), (2, Level::High), (3, Level::Step(1))];
            self.uint(tag).map(|v| level(v, &levels))
        };
        let priority = self.uint(0x1443).map(|by| match by {
            0 => Level::Auto,
            _ => strength(0x1445).unwrap_or(Level::On),
        });
        notes
            .tone
            .extend(priority.map(ToneSetting::DynamicRangePriority));
    }

    fn olympus(&self, notes: &mut CameraNotes) {
        const MODES: [(u32, &str); 18] = [
            (1, "Vivid"),
            (2, "Natural"),
            (3, "Muted"),
            (4, "Portrait"),
            (5, "i-Enhance"),
            (6, "e-Portrait"),
            (7, "Color Creator"),
            (8, "Underwater"),
            (9, "Color Profile 1"),
            (10, "Color Profile 2"),
            (11, "Color Profile 3"),
            (12, "Monochrome Profile 1"),
            (13, "Monochrome Profile 2"),
            (14, "Monochrome Profile 3"),
            (17, "Art Mode"),
            (18, "Monochrome Profile 4"),
            (256, "Monotone"),
            (512, "Sepia"),
        ];
        let first = |directory, tag| self.sub(directory, tag)?.first().map(|&v| v as u32);
        // Four hexadecimal digits: 4353 is 1.101.
        let version = first(0x2010, 0x0104).filter(|&v| v != 0);
        notes.firmware = version.map(|v| format!("{:x}.{:03x}", v >> 12, v & 0xFFF));
        notes.style = style(first(0x2020, 0x0520), &MODES);
        let id = self.sub(0x2010, 0x0201).filter(|v| v.len() >= 4);
        let id = id.map(|v| vec![v[0] as u32, v[2] as u32, v[3] as u32]);
        notes.lens_id = id
            .filter(|v| v.iter().any(|&n| n != 0))
            .map(|numbers| LensId {
                system: LensSystem::FourThirds,
                numbers,
            });
        let mode = self.sub(0x2020, 0x0301).unwrap_or_default();
        notes.focus.mode = match *mode.as_slice() {
            // The second value's bits, where there is one: single, continuous and manual.
            [_, bits, ..] if bits > 0.0 => match bits as u32 {
                b if b & 0x05 != 0 && b & 0x10 != 0 => Some(FocusMode::Direct),
                b if b & 0x10 != 0 => Some(FocusMode::Manual),
                b if b & 0x04 != 0 => Some(FocusMode::Continuous),
                b if b & 0x01 != 0 => Some(FocusMode::Single),
                _ => None,
            },
            [first, ..] => match first as u32 {
                0 => Some(FocusMode::Single),
                1 | 2 => Some(FocusMode::Continuous),
                10 => Some(FocusMode::Manual),
                _ => None,
            },
            _ => None,
        };
        // Up to 64 areas, their left, top, right and bottom in 255ths.
        let areas = self.sub(0x2020, 0x0304).unwrap_or_default();
        notes.focus.areas = areas
            .iter()
            .map(|&v| (v as u32).to_be_bytes().map(|b| f64::from(b) / 255.0))
            .filter(|[left, top, right, bottom]| right > left && bottom > top)
            .map(|[left, top, right, bottom]| FocusArea {
                x: (left + right) / 2.0,
                y: (top + bottom) / 2.0,
                width: right - left,
                height: bottom - top,
                in_focus: None,
            })
            .collect();
        // The point chosen, by touch or by keys, is placed better than its area.
        let point = self.sub(0x2020, 0x0305).unwrap_or_default();
        if let (&[_, x, y, ..], [area]) = (point.as_slice(), notes.focus.areas.as_mut_slice())
            && [x, y].iter().all(|v| (0.0..=1.0).contains(v))
        {
            (area.x, area.y) = (x, y);
        }
        notes.tone.extend(self.sub(0x2020, 0x050F).and_then(|v| {
            Some(ToneSetting::Gradation(match v.get(..3)? {
                [-1.0, -1.0, 1.0] => Level::Low,
                [1.0, -1.0, 1.0] => Level::High,
                [0.0, -1.0, 1.0] if v.get(3) == Some(&1.0) => Level::Auto,
                [0.0, -1.0, 1.0] => Level::Off,
                _ => return None,
            }))
        }));
    }

    fn panasonic(&self, notes: &mut CameraNotes) {
        const STYLES: [(u32, &str); 19] = [
            (0, "Auto"),
            (1, "Standard"),
            (2, "Vivid"),
            (3, "Natural"),
            (4, "Monochrome"),
            (5, "Scenery"),
            (6, "Portrait"),
            (8, "Cinelike D"),
            (9, "Cinelike V"),
            (11, "L. Monochrome"),
            (12, "Like709"),
            (15, "L. Monochrome D"),
            (16, "Flat"),
            (17, "V-Log"),
            (18, "Cinelike D2"),
            (19, "Cinelike V2"),
            (20, "L. Monochrome S"),
            (21, "L. Classic Neo"),
            (22, "Leica Monochrome"),
        ];
        const FILMS: [(u32, &str); 9] = [
            (1, "Standard"),
            (2, "Dynamic"),
            (3, "Nature"),
            (4, "Smooth"),
            (5, "Standard (B&W)"),
            (6, "Dynamic (B&W)"),
            (7, "Smooth (B&W)"),
            (10, "Nostalgic"),
            (11, "Vibrant"),
        ];
        let version = self
            .bytes(0x02)
            .filter(|v| v.len() == 4 && v.iter().any(|&b| b != 0));
        notes.firmware = version.map(|v| match v.iter().all(u8::is_ascii_digit) {
            true => latin(v),
            false if v[3] == 0 => format!("{}.{}", v[1], v[2]),
            false => format!("{}.{}.{}", v[1], v[2], v[3]),
        });
        let film = self.uint(0x42).filter(|&v| v != 0);
        notes.style = style(self.uint(0x89), &STYLES).or_else(|| style(film, &FILMS));
        notes.focus.mode = self.uint(0x07).and_then(|v| {
            Some(match v {
                1 | 4 | 6 => FocusMode::Single,
                5 | 7 => FocusMode::Continuous,
                8 => FocusMode::Automatic,
                2 => FocusMode::Manual,
                _ => return None,
            })
        });
        let pair = |tag| {
            let [x, y] = self.numbers(tag)?.first_chunk().copied()?;
            // More than all of it stands for none.
            let inside = |v: f64| v.is_finite() && (0.0..=1.0).contains(&v);
            (inside(x) && inside(y)).then_some((x, y))
        };
        if let Some((x, y)) = pair(0x4D) {
            let (width, height) = pair(0xDE).unwrap_or((0.0, 0.0));
            notes.focus.areas = vec![FocusArea {
                x,
                y,
                width,
                height,
                in_focus: None,
            }];
        }
        // The lens's own numbers, in the note or in the raw directory.
        let own = |tag| {
            self.uint(tag)
                .or_else(|| Some(self.fields.number(Role::Exif, tag)? as u32))
        };
        if let (Some(make), Some(model)) = (own(0xC4), own(0xC5).or_else(|| own(0xE4)))
            && make != 0xFFFF
            && (make, model) != (0, 0)
        {
            notes.lens_id = Some(LensId {
                system: LensSystem::FourThirds,
                numbers: vec![make, model & 0xFF, model >> 8],
            });
        }
        notes.tone.extend(self.uint(0x79).map(|v| {
            let levels = [
                (0, Level::Off),
                (1, Level::Low),
                (2, Level::Standard),
                (3, Level::High),
            ];
            ToneSetting::IntelligentDRange(level(v, &levels))
        }));
    }

    fn pentax(&self, notes: &mut CameraNotes) {
        const TONES: [(u32, &str); 31] = [
            (0, "Natural"),
            (1, "Bright"),
            (2, "Portrait"),
            (3, "Landscape"),
            (4, "Vibrant"),
            (5, "Monochrome"),
            (6, "Muted"),
            (7, "Reversal Film"),
            (8, "Bleach Bypass"),
            (9, "Radiant"),
            (10, "Cross Processing"),
            (11, "Flat"),
            (256, "Standard"),
            (257, "Vivid"),
            (258, "Monotone"),
            (259, "Soft Monotone"),
            (260, "Hard Monotone"),
            (261, "Hi-Contrast B&W"),
            (262, "Positive Film"),
            (263, "Bleach Bypass 2"),
            (264, "Retro"),
            (265, "HDR Tone"),
            (266, "Cross Processing 2"),
            (267, "Negative Film"),
            (0x8000, "Standard"),
            (0x8001, "Hard"),
            (0x8002, "Soft"),
            (0x8100, "Standard"),
            (0x8101, "Solid"),
            (0x8102, "Soft"),
            (0x8103, "High Contrast"),
        ];
        notes.style = style(self.uint(0x4F), &TONES);
        notes.firmware = self.fields.text(Role::Main, 0x0131).and_then(|s| {
            Some(
                s.rsplit_once(" Ver")?
                    .1
                    .trim_start_matches('.')
                    .trim()
                    .to_owned(),
            )
        });
        notes.focus.mode = self.uint(0x0D).and_then(|v| {
            Some(match v {
                3 | 0x8003 => FocusMode::Manual,
                16 | 32 | 272 | 288 => FocusMode::Single,
                17 | 33 | 273 => FocusMode::Continuous,
                18 | 274 => FocusMode::Automatic,
                _ => return None,
            })
        });
        // From 65530 on it is how the point was chosen, not which.
        let point = self.uint(0x0E).filter(|&p| (1..65530).contains(&p));
        notes.focus.point = point.map(|p| p as u16);
        let id = self.bytes(0x3F).and_then(|b| b.first_chunk::<2>());
        notes.lens_id = id
            .filter(|id| **id != [0, 0])
            .map(|&[series, model]| LensId {
                system: LensSystem::Pentax,
                numbers: vec![series.into(), model.into()],
            });
        // Hidden by the date and time the photo was taken.
        let word = |tag, least: usize| {
            let b = self.bytes(tag).filter(|b| b.len() >= least)?;
            let whole = b.iter().chain(&[0; 4]).take(4);
            Some(whole.fold(0u32, |v, &b| v << 8 | u32::from(b)))
        };
        if let (Some(hidden), Some(date), Some(time)) =
            (word(0x5D, 4), word(0x06, 4), word(0x07, 3))
        {
            notes.shutter_count = Some(hidden ^ date ^ !time);
        }
        notes.tone.extend(self.bytes(0x69).and_then(|b| {
            let levels = [(0, Level::Off), (1, Level::On)];
            Some(ToneSetting::HighlightCorrection(level(
                (*b.first()?).into(),
                &levels,
            )))
        }));
    }
}

/// The lens corrections beside the raw image, in whichever form the camera has them.
fn correction(fields: &Fields) -> Correction {
    let tables = tables(fields);
    match tables.is_empty() {
        true => polynomials(fields),
        false => tables,
    }
}

/// Those of Olympus, Panasonic and Nikon's Z: numbers of a polynomial in the radius. Each form was
/// found by measuring how far the cameras' own JPEGs had moved their raw images' detail: see
/// `docs/METADATA.md`.
pub(super) fn polynomials(fields: &Fields) -> Correction {
    const STEPS: usize = 64;
    let table = |of: &dyn Fn(f64) -> f64| -> Vec<(f64, f64)> {
        let at = (0..=STEPS).map(|i| i as f64 / STEPS as f64);
        at.map(|r| (r, of(r))).collect()
    };
    let olympus = |tag, n: usize| {
        let v = fields.numbers(Role::MakerSub(Vendor::Olympus, 0x2040), tag)?;
        // All zeros is what a lens without a chip leaves.
        (v.len() == n && v[..3].iter().any(|&v| v != 0.0)).then_some(v)
    };
    let mut out = Correction::default();
    if let Some(k) = olympus(0x150A, 4) {
        out.distortion = table(&|r| {
            let r2 = r * r;
            k[3] * (1.0 + r2 * (k[0] + r2 * (k[1] + r2 * k[2])))
        });
    }
    if let Some(k) = olympus(0x150C, 6) {
        let side = |k: &[f64]| table(&|r| 1.0 + k[0] + r * r * (k[1] + r * r * k[2]));
        (out.red, out.blue) = (side(&k[..3]), side(&k[3..]));
    }
    if let Some(bent) = panasonic_distortion(fields) {
        out.distortion = table(&bent);
    }
    if let Some([a, b, c, less]) = nikon_distortion(fields) {
        out.distortion = table(&|r| (1.0 - less) * (1.0 + r * (a + r * (b + r * c))));
    }
    out
}

/// Panasonic's says where the lens's `r` should be; what is asked is where a place's light is.
fn panasonic_distortion(fields: &Fields) -> Option<impl Fn(f64) -> f64> {
    let data = fields.bytes(Role::Main, 0x0119)?;
    let v: Vec<f64> = reads::words(data, 0, 2, 16, true)?
        .into_iter()
        .map(|v| f64::from(v as u16 as i16))
        .collect();
    let edge = |tag| fields.number(Role::Main, tag);
    let (high, wide) = (edge(6)? - edge(4)?, edge(7)? - edge(5)?);
    // The correction was on, and its radius is of the whole sensor, however the picture is cut.
    let on = v[7] as i16 & 15 == 1 && v[12] > 0.0 && high > 0.0 && wide > 0.0;
    let corner = wide.hypot(high) / 2.0 / v[12];
    let [a, b, c, scale] = [v[8], v[4], v[11], v[5]].map(|v| v / 32768.0);
    let some = [a, b, c, scale].iter().any(|&v| v != 0.0);
    (on && some).then_some(move |r: f64| {
        let wanted = r * corner;
        let grown = |r: f64| {
            let r2 = r * r;
            1.0 + r2 * (a + r2 * (b + r2 * c))
        };
        let from = (0..50).fold(wanted, |from, _| wanted / grown(from));
        (1.0 + scale) / grown(from)
    })
}

/// Three numbers of Nikon's Z cameras, and how much smaller all is shown. The block has two more
/// parts, for vignetting and lateral colour, which measurements did not bear out in any reading.
fn nikon_distortion(fields: &Fields) -> Option<[f64; 4]> {
    let sizes = fields.numbers(Role::Maker(Vendor::Nikon), 0x1B)?;
    // shortcut: only of the whole sensor, no file with a crop being at hand; when one is.
    if sizes.len() < 5 || sizes[1..3] != sizes[3..5] {
        return None;
    }
    let info = fields.bytes(Role::Image, 0xC7D5)?;
    let tiff = Tiff::new(info.strip_prefix(b"Nikon\0")?.get(4..)?)?;
    let directory = tiff.ifd(tiff.first_ifd).ok()?;
    let data = tiff.bytes_of(&directory, 5).ok()??;
    if !data.starts_with(b"0100") || data.get(16..20)? != [4, 0, 0, 0] {
        return None;
    }
    let ratio = |at: usize| {
        let v = reads::words(data, at, 4, 2, true)?;
        let v = [v[0], v[1]].map(|v| f64::from(v as i32));
        (v[1] != 0.0).then(|| v[0] / v[1])
    };
    let k = [ratio(20)?, ratio(28)?, ratio(36)?, ratio(64)?];
    k.iter().any(|&v| v != 0.0).then_some(k)
}

/// Those of Sony and Fujifilm: values by place.
pub(super) fn tables(fields: &Fields) -> Correction {
    let numbers = |tag| fields.numbers(Role::Image, tag);
    // How many values, then they, halfway between steps from the centre to the corner.
    let sony = |tag, lists: usize| {
        let v = numbers(tag)?;
        let n = *v.first()? as usize / lists;
        let list = v.get(1..1 + n * lists)?.to_vec();
        // All zeros is what a lens without a chip leaves.
        (n >= 2 && list.iter().any(|&v| v != 0.0)).then_some((n, list))
    };
    let placed = |list: &[f64], of: &dyn Fn(f64) -> f64| {
        let n = list.len();
        let at = |i: usize| (i as f64 + 0.5) / (n as f64 - 1.0);
        list.iter()
            .enumerate()
            .map(|(i, &v)| (at(i), of(v)))
            .collect()
    };
    let mut out = Correction::default();
    if let Some((_, list)) = sony(0x7037, 1) {
        out.distortion = placed(&list, &|v| 1.0 + v / 16384.0);
    }
    if let Some((n, list)) = sony(0x7035, 2) {
        out.red = placed(&list[..n], &|v| 1.0 + v / 2_097_152.0);
        out.blue = placed(&list[n..], &|v| 1.0 + v / 2_097_152.0);
    }
    // With the camera's shading compensation on, the samples have been brightened already.
    let dark = fields.number(Role::Maker(Vendor::Sony), 0x2011) == Some(0.0);
    if let Some((_, list)) = sony(0x7032, 1).filter(|_| dark) {
        // The light to add, in stops: 2^(v / 8192) - 1 of them each way.
        let left = |v: f64| (1.0 - (v / 8192.0).exp2()).exp2();
        out.vignetting = placed(&list, &left);
    }
    // A scale, the places, then the values: percent.
    let fuji = |tag, lists: usize| {
        let v = numbers(tag)?;
        let n = (v.len().checked_sub(1)?) / (lists + 1);
        let places = v.get(1..=n)?;
        let rising = places.windows(2).all(|p| p[0] < p[1]) && n >= 2;
        let list = move |i: usize| -> Vec<(f64, f64)> {
            let values = &v[1 + n * (i + 1)..1 + n * (i + 2)];
            v[1..=n]
                .iter()
                .copied()
                .zip(values.iter().copied())
                .collect()
        };
        rising.then_some(list)
    };
    let scaled = |list: Vec<(f64, f64)>, of: &dyn Fn(f64) -> f64| {
        list.into_iter()
            .map(|(at, v)| (at, of(v)))
            .collect::<Vec<_>>()
    };
    if let Some(list) = fuji(0xF00B, 1) {
        out.distortion = scaled(list(0), &|v| 1.0 + v / 100.0);
    }
    if let Some(list) = fuji(0xF00F, 2) {
        out.red = scaled(list(0), &|v| 1.0 + v);
        out.blue = scaled(list(1), &|v| 1.0 + v);
    }
    if let Some(list) = fuji(0xF010, 1) {
        out.vignetting = scaled(list(0), &|v| v / 100.0);
    }
    out
}
