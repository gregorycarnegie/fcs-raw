//! Lens corrections: distortion, lateral colour and darkened corners, from the file's own data, a
//! lens profile (Lensfun's or Adobe's LCP) or the caller's.

use super::params::OpticsParams;
use crate::dng::opcodes::Warp;
use crate::raw::{Raw, between, filling};
use crate::xml::{self, Element};
use crate::{Error, LensProfile, Result};

/// Even steps from the centre to the corner of a [`LensProfile`]'s tables.
const STEPS: usize = 128;

/// How a picture was taken, to choose from a profile's measurements by.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shooting {
    /// The focal length in millimetres.
    pub focal_length: f32,
    /// The f-number.
    pub aperture: f32,
    /// The distance to the subject in metres; infinity if unknown.
    pub distance: f32,
    /// How many times smaller than 36 x 24 mm the sensor is, across.
    pub crop_factor: f32,
}

/// Where a fisheye lens puts light that comes in at an angle: how far from the picture's centre.
///
/// A lens that keeps straight lines straight puts it at the tangent of the angle, which no picture
/// is large enough for near a right angle. See [`LensProfile::straightened`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Projection {
    /// As far out as the angle: Lensfun's `fisheye`.
    Equidistant,
    /// By the sine of half the angle, which keeps areas as they are: most fisheyes for full frame.
    Equisolid,
    /// By the angle's sine.
    Orthographic,
    /// By the tangent of half the angle, which keeps small shapes as they are.
    Stereographic,
    /// As M. Thoby measured Nikon's 10.5 mm lens.
    Thoby,
}

impl Projection {
    /// What Lensfun calls it. Its other types are of no fisheye.
    fn of_lensfun(name: &str) -> Option<Self> {
        Some(match name {
            "fisheye" => Self::Equidistant,
            "equisolid" => Self::Equisolid,
            "orthographic" => Self::Orthographic,
            "stereographic" => Self::Stereographic,
            "fisheye_thoby" => Self::Thoby,
            _ => return None,
        })
    }

    /// How far out light at `angle` lands, in focal lengths.
    fn out(self, angle: f64) -> f64 {
        match self {
            Self::Equidistant => angle,
            Self::Equisolid => 2.0 * (angle / 2.0).sin(),
            Self::Orthographic => angle.sin(),
            Self::Stereographic => 2.0 * (angle / 2.0).tan(),
            Self::Thoby => 1.47 * (0.713 * angle).sin(),
        }
    }
}

/// How long `at` is. `f64::hypot` is a slow call, for numbers far larger than a picture's.
fn far([x, y]: [f64; 2]) -> f64 {
    (x * x + y * y).sqrt()
}

/// One measurement of a profile: its focal length, what else it was made at, and its numbers.
type Measured = (f32, [f32; 2], Vec<f32>);

/// `measured` at `focal`: of those made nearest to `at` (aperture in stops, and one over the
/// distance), between the two focal lengths around it.
fn measured_at(measured: &[Measured], focal: f32, at: [f32; 2]) -> Option<Vec<f32>> {
    let apart = |m: &Measured| (m.1[0] - at[0]).abs() + (m.1[1] - at[1]).abs();
    let best = |side: &dyn Fn(f32) -> bool| {
        let of_side = measured.iter().filter(|m| side(m.0));
        of_side.min_by(|a, b| {
            let far = |m: &Measured| (m.0 - focal).abs();
            far(a)
                .total_cmp(&far(b))
                .then(apart(a).total_cmp(&apart(b)))
        })
    };
    let (below, above) = (best(&|f| f <= focal), best(&|f| f >= focal));
    let (a, b) = match (below, above) {
        (Some(a), Some(b)) => (a, b),
        (a, b) => (a.or(b)?, a.or(b)?),
    };
    let t = if b.0 > a.0 {
        (focal - a.0) / (b.0 - a.0)
    } else {
        0.0
    };
    let blend = a.2.iter().zip(&b.2).map(|(a, b)| a + (b - a) * t);
    Some(blend.collect())
}

impl LensProfile {
    /// The profile of `lens` in a Lensfun database file (`xml`), for a picture `w` x `h` taken as
    /// `shooting` says. Between focal lengths its numbers are taken to change evenly.
    ///
    /// A fisheye's picture stays a fisheye's: see [`LensProfile::straight_from_lensfun`].
    pub fn from_lensfun(
        xml: &str,
        lens: &str,
        shooting: Shooting,
        size: (u32, u32),
    ) -> Result<Self> {
        Ok(Self::of_lensfun(xml, lens, shooting, size)?.0)
    }

    /// As [`LensProfile::from_lensfun`], and the picture of a lens the file says is a fisheye is
    /// [straightened](LensProfile::straightened).
    pub fn straight_from_lensfun(
        xml: &str,
        lens: &str,
        shooting: Shooting,
        size: (u32, u32),
    ) -> Result<Self> {
        let (profile, fisheye) = Self::of_lensfun(xml, lens, shooting, size)?;
        match fisheye {
            Some((projection, focal_length)) => {
                let shooting = Shooting {
                    focal_length,
                    ..shooting
                };
                profile.straightened(projection, shooting, size)
            }
            None => Ok(profile),
        }
    }

    /// This profile, for a fisheye lens of `projection`, made to draw straight lines straight as
    /// well: a picture `w` x `h` taken as `shooting` says, of which the focal length and the crop
    /// factor count.
    ///
    /// The corners are drawn out and partly lost, and the middle shrinks, to half its size at
    /// most, so that as much as can be is kept without an empty edge.
    pub fn straightened(
        self,
        projection: Projection,
        shooting: Shooting,
        size: (u32, u32),
    ) -> Result<Self> {
        /// Half the diagonal of a 36 x 24 mm sensor.
        const HALF: f64 = 21.633_307_652_783_937;
        let crop = f64::from(shooting.crop_factor);
        self.flattened(
            projection,
            f64::from(shooting.focal_length) * crop / HALF,
            size,
        )
    }

    /// [`LensProfile::straightened`] for a focal length counted in half diagonals.
    fn flattened(self, projection: Projection, focal: f64, (w, h): (u32, u32)) -> Result<Self> {
        if !(0.01..1000.0).contains(&focal) {
            return Err("fisheye lens has no focal length".into());
        }
        let bent = self.distortion.as_ref();
        // Where channel `c` of what belongs `r` out is, for a straight picture of focal length
        // `new`.
        let source = |c: usize, r: f64, new: f64| {
            let out = projection.out((r / new).atan()) * focal;
            let bend = bent.map_or(1.0, |t| between(&t[c], out * (t[c].len() - 1) as f64));
            out * bend
        };
        let (wide, high) = (f64::from(w.max(1)), f64::from(h.max(1)));
        let short = wide.min(high) / wide.hypot(high);
        // A shorter focal length shows more. The middle of the long sides is the first to run out.
        let (mut out, mut fits) = (focal / 2.0, focal * 2.0);
        if source(1, short, out) <= short {
            fits = out;
        }
        for _ in 0..40 {
            let middle = (out + fits) / 2.0;
            if source(1, short, middle) <= short {
                fits = middle;
            } else {
                out = middle;
            }
        }
        let table = |c| {
            // The middle itself is a limit.
            let step = |i| (i as f64 / STEPS as f64).max(1e-6);
            let step = |i| (source(c, step(i), fits) / step(i)) as f32;
            (0..=STEPS).map(step).collect()
        };
        Self {
            distortion: Some(std::array::from_fn(table)),
            ..self
        }
        .checked()
    }

    /// What a Lensfun file says of `lens`, and how a fisheye projects, with its focal length in
    /// millimetres.
    fn of_lensfun(
        xml: &str,
        lens: &str,
        shooting: Shooting,
        (w, h): (u32, u32),
    ) -> Result<(Self, Option<(Projection, f32)>)> {
        let root = xml::parse(xml)?;
        let text = |e: &Element, name: &str| -> Option<String> {
            // Without a language, for the name every language has.
            let mut all = e.all(name);
            let plain = all.find(|c| c.attributes.is_empty());
            plain.map(|c| c.text.trim().to_owned())
        };
        let wanted = plain(lens);
        let crop = |e: &Element| text(e, "cropfactor").and_then(|t| t.parse::<f32>().ok());
        // Several sensors' entries may name the lens: that of the nearest one no smaller.
        let entry = root
            .all("lens")
            .filter(|e| {
                let model = text(e, "model").unwrap_or_default();
                let maker = text(e, "maker").unwrap_or_default();
                plain(&model) == wanted || plain(&format!("{maker} {model}")) == wanted
            })
            .min_by(|a, b| {
                let key = |e: &Element| {
                    let crop = crop(e).unwrap_or(1.0);
                    let short = crop > shooting.crop_factor * 1.05;
                    (short, (crop - shooting.crop_factor).abs())
                };
                let (a, b) = (key(a), key(b));
                a.0.cmp(&b.0).then(a.1.total_cmp(&b.1))
            })
            .ok_or_else(|| Error::Unsupported(format!("no profile for the lens {lens}")))?;
        let calibration = entry
            .all("calibration")
            .next()
            .ok_or("lens profile has no calibration")?;
        let number = |e: &Element, name: &str| -> Option<f32> {
            let v = e.attribute("", name)?.trim().parse::<f32>().ok()?;
            v.is_finite().then_some(v)
        };
        let focal = |e: &Element| number(e, "focal").or_else(|| number(e, "focal-min"));
        // Its radii are counted from half the short side of the sensor it was measured on.
        let (wide, high) = (f64::from(w.max(1)), f64::from(h.max(1)));
        let corner = wide.hypot(high) / wide.min(high);
        let ratio = f64::from(crop(entry).unwrap_or(1.0) / shooting.crop_factor.max(0.01));
        let short = corner * ratio;
        let list = |kind: &str, model: &str, names: &[&str], plain: &[f32]| -> Vec<Measured> {
            let of = calibration.all(kind);
            of.filter(|e| e.attribute("", "model") == Some(model))
                .filter_map(|e| {
                    let values = names.iter().zip(plain);
                    let values = values.map(|(n, d)| number(e, n).unwrap_or(*d)).collect();
                    let made = [
                        number(e, "aperture").map_or(0.0, |a| 2.0 * a.max(0.1).log2()),
                        number(e, "distance").map_or(0.0, |d| 1.0 / d.max(0.01)),
                    ];
                    Some((focal(e)?, made, values))
                })
                .collect()
        };
        let at = [
            2.0 * shooting.aperture.max(0.1).log2(),
            1.0 / shooting.distance.max(0.01),
        ];
        let find = |kind, model, names: &[&str], plain: &[f32]| {
            measured_at(&list(kind, model, names, plain), shooting.focal_length, at)
        };
        type Scale = Box<dyn Fn(f64) -> f64>;
        let bend: Option<Scale> =
            if let Some(k) = find("distortion", "ptlens", &["a", "b", "c"], &[0.0; 3]) {
                let [a, b, c] = [k[0], k[1], k[2]].map(f64::from);
                Some(Box::new(move |r| {
                    ((a * r + b) * r + c) * r + 1.0 - a - b - c
                }))
            } else if let Some(k) = find("distortion", "poly3", &["k1"], &[0.0]) {
                let k = f64::from(k[0]);
                Some(Box::new(move |r| 1.0 - k + k * r * r))
            } else if let Some(k) = find("distortion", "poly5", &["k1", "k2"], &[0.0; 2]) {
                let (a, b) = (f64::from(k[0]), f64::from(k[1]));
                Some(Box::new(move |r| 1.0 + r * r * (a + b * r * r)))
            } else {
                None
            };
        let sides: Option<[Scale; 2]> =
            if let Some(k) = find("tca", "linear", &["kr", "kb"], &[1.0; 2]) {
                Some([k[0], k[1]].map(|k| Box::new(move |_| f64::from(k)) as Scale))
            } else {
                let names = ["vr", "cr", "br", "vb", "cb", "bb"];
                let k = find("tca", "poly3", &names, &[1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
                k.map(|k| {
                    [0, 3].map(|i| {
                        let [v, c, b] = [k[i], k[i + 1], k[i + 2]].map(f64::from);
                        Box::new(move |r: f64| v + r * (c + b * r)) as Scale
                    })
                })
            };
        let table = |scale: &dyn Fn(f64) -> f64, by: f64| -> Vec<f32> {
            let step = |i| scale(i as f64 / STEPS as f64 * by) as f32;
            (0..=STEPS).map(step).collect()
        };
        let distortion = (bend.is_some() || sides.is_some()).then(|| {
            std::array::from_fn(|c| {
                let scale = |r: f64| {
                    let bent = bend.as_ref().map_or(1.0, |f| f(r));
                    let side = sides.as_ref().filter(|_| c != 1).map(|s| &s[c / 2]);
                    bent * side.map_or(1.0, |f| f(r * bent))
                };
                table(&scale, short)
            })
        });
        // Its radii, unlike those, are counted from the corner.
        let light = find("vignetting", "pa", &["k1", "k2", "k3"], &[0.0; 3]);
        let vignetting = light.map(|k| {
            let [a, b, c] = [k[0], k[1], k[2]].map(f64::from);
            table(
                &|r| {
                    let r2 = r * r;
                    1.0 + r2 * (a + r2 * (b + r2 * c))
                },
                ratio,
            )
        });
        let kind = text(entry, "type").and_then(|t| Projection::of_lensfun(&t));
        let fisheye = kind.map(|kind| {
            // The length measured in the middle, where the bend has its part too.
            let real = calibration
                .all("distortion")
                .filter_map(|e| Some((focal(e)?, [0.0; 2], vec![number(e, "real-focal")?])));
            let real = measured_at(&real.collect::<Vec<_>>(), shooting.focal_length, [0.0; 2]);
            let middle = bend.as_ref().map_or(1.0, |f| f(0.0)) as f32;
            (kind, real.map_or(shooting.focal_length, |k| k[0] / middle))
        });
        let profile = Self {
            name: text(entry, "model").unwrap_or_default(),
            distortion,
            vignetting,
        };
        Ok((profile.checked()?, fisheye))
    }

    /// The profile in an Adobe LCP file (`xml`), for a picture `w` x `h` taken as `shooting` says.
    /// A fisheye's picture is [straightened](LensProfile::straightened).
    pub fn from_lcp(xml: &str, shooting: Shooting, (w, h): (u32, u32)) -> Result<Self> {
        let root = xml::parse(xml)?;
        // Simple values are attributes in some files and elements in others.
        fn value(e: &Element, name: &str) -> Option<f32> {
            let own = e.attributes.iter().find(|(n, _)| n.local == name);
            let text = own.map(|(_, v)| v.as_str());
            let text = text.or_else(|| e.all(name).next().map(|c| c.text.as_str()))?;
            text.trim().parse().ok().filter(|v: &f32| v.is_finite())
        }
        /// The structure `name` of `e`, its fields its own or its Description's.
        fn part<'a>(e: &'a Element, name: &'a str) -> Option<&'a Element> {
            let part = e.all(name).next()?;
            Some(part.all("Description").next().unwrap_or(part))
        }
        let profiles = root
            .find(&|e| e.name.local == "CameraProfiles")
            .ok_or("not an LCP lens profile")?;
        let list = profiles
            .children
            .first()
            .ok_or("LCP lens profile is empty")?;
        let mut name = String::new();
        let mut measured = (Vec::<Measured>::new(), Vec::<Measured>::new());
        let mut fisheye = false;
        for item in list.all("li") {
            let item = item.all("Description").next().unwrap_or(item);
            if name.is_empty() {
                let find = |n: &str| {
                    let own = item.attributes.iter().find(|(a, _)| a.local == n);
                    let own = own.map(|(_, v)| v.clone());
                    own.or_else(|| item.all(n).next().map(|c| c.text.trim().to_owned()))
                };
                name = find("LensPrettyName")
                    .or_else(|| find("Lens"))
                    .unwrap_or_default();
            }
            let Some(focal) = value(item, "FocalLength") else {
                continue;
            };
            let at = [
                value(item, "ApertureValue").unwrap_or(0.0),
                1.0 / value(item, "FocusDistance")
                    .unwrap_or(f32::INFINITY)
                    .max(0.01),
            ];
            // A fisheye's numbers are the same ones, by the angle in place of its tangent.
            let Some(model) = part(item, "PerspectiveModel").or_else(|| {
                let model = part(item, "FisheyeModel")?;
                fisheye = true;
                Some(model)
            }) else {
                continue;
            };
            let radial = |e: &Element| {
                let k = |i: u8| value(e, &format!("RadialDistortParam{i}")).unwrap_or(0.0);
                [k(1), k(2), k(3)]
            };
            // In long sides of the picture.
            let length = |e: &Element| value(e, "FocalLengthX");
            let green = part(model, "ChromaticGreenModel").unwrap_or(model);
            let main = length(green).or_else(|| length(model));
            if let Some(length) = main.filter(|&l| l > 0.0) {
                let mut values = vec![length];
                values.extend(radial(green));
                for side in ["ChromaticRedModel", "ChromaticBlueModel"] {
                    let side = part(model, side);
                    values.push(side.and_then(|e| value(e, "ScaleFactor")).unwrap_or(1.0));
                    values.extend(side.map_or([0.0; 3], radial));
                }
                measured.0.push((focal, at, values));
            }
            if let Some(light) = part(model, "VignetteModel")
                && let Some(length) = length(light).or(main).filter(|&l| l > 0.0)
            {
                let k = |i: u8| value(light, &format!("VignetteModelParam{i}")).unwrap_or(0.0);
                measured.1.push((focal, at, vec![length, k(1), k(2), k(3)]));
            }
        }
        let at = [
            2.0 * shooting.aperture.max(0.1).log2(),
            1.0 / shooting.distance.max(0.01),
        ];
        let (wide, high) = (f64::from(w.max(1)), f64::from(h.max(1)));
        // From half diagonals to focal lengths.
        let by = |length: f32| wide.hypot(high) / 2.0 / (f64::from(length) * wide.max(high));
        let sum = |k: &[f32], r: f64| {
            let r2 = r * r;
            let [a, b, c] = [k[0], k[1], k[2]].map(f64::from);
            1.0 + r2 * (a + r2 * (b + r2 * c))
        };
        let steps = |f: &dyn Fn(f64) -> f64| -> Vec<f32> {
            let step = |i| f(i as f64 / STEPS as f64) as f32;
            (0..=STEPS).map(step).collect()
        };
        let bent = measured_at(&measured.0, shooting.focal_length, at);
        let light = measured_at(&measured.1, shooting.focal_length, at);
        let focal = bent.as_ref().map(|k| 1.0 / by(k[0]));
        let profile = Self {
            name,
            distortion: bent.map(|k| {
                let by = by(k[0]);
                std::array::from_fn(|c| {
                    steps(&|r| {
                        let r = r * by;
                        let green = sum(&k[1..4], r);
                        match c {
                            1 => green,
                            // Theirs are of green's image, once that is bent.
                            c => {
                                let side = &k[4 + c / 2 * 4..][..4];
                                green * f64::from(side[0]) * sum(&side[1..], r * green)
                            }
                        }
                    })
                })
            }),
            vignetting: light.map(|k| steps(&|r| sum(&k[1..], r * by(k[0])))),
        };
        match focal.filter(|_| fisheye) {
            Some(focal) => profile.flattened(Projection::Equidistant, focal, (w, h)),
            None => profile.checked(),
        }
    }

    /// Refuses a profile that would fold the picture over or make light of none.
    fn checked(self) -> Result<Self> {
        self.is_usable()
            .then_some(self)
            .ok_or_else(|| "lens profile does not describe a lens".into())
    }
}

/// Letters and digits alone, in lower case.
fn plain(name: &str) -> String {
    let kept = name.chars().filter(|c| c.is_alphanumeric());
    kept.flat_map(char::to_lowercase).collect()
}

/// The corrections of one picture, ready to be looked up by place.
#[derive(Clone, Debug)]
pub(crate) struct Lens {
    /// The middle of the default crop in the active area, and half its diagonal, in pixels.
    centre: [f64; 2],
    half: f64,
    /// The file's own distortion, with the active area it counts in.
    warp: Option<(Warp, [f64; 2])>,
    bent: Option<[Vec<f32>; 3]>,
    light: Option<Vec<f32>>,
    barrel: f64,
    sides: [f64; 2],
    corners: f64,
    /// How many times larger to show the picture, so that no edge of it is empty.
    zoom: f64,
}

impl Lens {
    pub(crate) fn new(raw: &Raw, profile: Option<&LensProfile>, params: &OpticsParams) -> Self {
        let (x, y, w, h) = raw.crop;
        let (w, h) = (f64::from(w), f64::from(h));
        let (_, _, aw, ah) = raw.active_area;
        // The file's own data comes first, and either serves once.
        let warp = raw.warp.clone().filter(|_| params.distortion);
        let bent = profile.and_then(|p| p.distortion.clone());
        let light = profile.and_then(|p| p.vignetting.clone());
        let mut lens = Self {
            centre: [f64::from(x) + w / 2.0, f64::from(y) + h / 2.0],
            half: (w.hypot(h) / 2.0).max(1.0),
            bent: bent.filter(|_| params.distortion && warp.is_none()),
            warp: warp.map(|warp| (warp, [f64::from(aw), f64::from(ah)])),
            light: light.filter(|_| params.vignetting && !raw.corrected.vignetting),
            barrel: f64::from(params.barrel) * 0.1,
            sides: params.red_blue_scale.map(|v| 1.0 + f64::from(v) / 1000.0),
            corners: f64::from(params.corners),
            zoom: 1.0,
        };
        // The file's own distortion fills the picture as its writer meant it to.
        if lens.bent.is_some() || lens.barrel != 0.0 {
            let centre = lens.centre;
            lens.zoom = filling([w / 2.0, h / 2.0], |c, p| {
                let from = lens.source(c, [0, 1].map(|k| centre[k] + p[k]));
                [0, 1].map(|k| from[k] - centre[k])
            });
        }
        lens
    }

    /// Whether the picture's pixels stay where they are.
    pub(crate) fn is_neutral(&self) -> bool {
        self.warp.is_none() && self.bent.is_none() && self.barrel == 0.0 && self.sides == [1.0; 2]
    }

    /// Whether light is added anywhere.
    pub(crate) fn is_lit(&self) -> bool {
        self.light.is_some() || self.corners != 0.0
    }

    /// Whether red, green and blue come from different places.
    pub(crate) fn is_coloured(&self) -> bool {
        let own = self.warp.as_ref().is_some_and(|(w, _)| w.planes.len() > 1);
        own || self.bent.is_some() || self.sides != [1.0; 2]
    }

    /// Where the lens put what belongs at `at`, both in pixels of the active area, for channel
    /// `c`.
    pub(crate) fn source(&self, c: usize, at: [f64; 2]) -> [f64; 2] {
        if self.is_neutral() {
            return at;
        }
        let away = [0, 1].map(|k| (at[k] - self.centre[k]) / self.zoom);
        let r = far(away) / self.half;
        // Barrel distortion draws the edges in: they are looked for nearer the centre.
        let mut scale = 1.0 - self.barrel * r * r;
        scale *= match c {
            0 => self.sides[0],
            2 => self.sides[1],
            _ => 1.0,
        };
        if let Some(bent) = &self.bent {
            let table = &bent[c];
            scale *= between(table, r * scale * (table.len() - 1) as f64);
        }
        let at = [0, 1].map(|k| self.centre[k] + away[k] * scale);
        match &self.warp {
            Some((warp, [w, h])) => warp.source(c, at, *w, *h),
            None => at,
        }
    }

    /// How many times brighter to make the light that landed at `at`, in pixels of the active
    /// area.
    pub(crate) fn gain(&self, at: [f64; 2]) -> f32 {
        if self.light.is_none() && self.corners == 0.0 {
            return 1.0;
        }
        let r = far([0, 1].map(|k| at[k] - self.centre[k])) / self.half;
        let left = match &self.light {
            Some(table) => between(table, r * (table.len() - 1) as f64),
            None => 1.0,
        };
        if self.corners == 0.0 {
            return (1.0 / left) as f32;
        }
        let r2 = (r * r).min(2.0);
        ((self.corners * r2).exp2() / left) as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use googletest::prelude::*;

    const SHOT: Shooting = Shooting {
        focal_length: 35.0,
        aperture: 4.0,
        distance: 10.0,
        crop_factor: 1.5,
    };

    const DATABASE: &str = r#"<lensdatabase version="2">
      <lens><maker>Maker</maker><model>20-50mm f/4</model><model lang="de">Zoom</model>
        <cropfactor>1.5</cropfactor>
        <calibration>
          <distortion model="ptlens" focal="20" a="0.01" b="-0.03" c="0.02"/>
          <distortion model="ptlens" focal="50" a="0.03" b="-0.01" c="0.0"/>
          <tca model="poly3" focal="20" br="0.0001" vr="1.0002" bb="-0.0001" vb="0.9998"/>
          <vignetting model="pa" focal="20" aperture="4" distance="1000" k1="-0.5" k2="0.1" k3="0"/>
          <vignetting model="pa" focal="20" aperture="11" distance="1000" k1="-0.1" k2="0" k3="0"/>
        </calibration></lens></lensdatabase>"#;

    #[gtest]
    fn a_lensfun_profile_is_read_between_its_focal_lengths() {
        let p = LensProfile::from_lensfun(DATABASE, "MAKER 20-50mm F/4", SHOT, (300, 200)).unwrap();
        expect_that!(p.name, eq("20-50mm f/4"));
        let [red, green, blue] = p.distortion.as_ref().unwrap();
        // Halfway: a 0.02, b -0.02, c 0.01; the corner is this many half short sides out.
        let r = 300f32.hypot(200.0) / 200.0;
        let bend = |r: f32| 0.02 * r.powi(3) - 0.02 * r * r + 0.01 * r + 0.99;
        expect_that!(green[STEPS], near(bend(r), 1e-5));
        expect_that!(green[0], near(0.99, 1e-6));
        let out = r * bend(r);
        expect_that!(
            red[STEPS],
            near(bend(r) * (1.0002 + 1e-4 * out * out), 1e-5)
        );
        expect_that!(
            blue[STEPS],
            near(bend(r) * (0.9998 - 1e-4 * out * out), 1e-5)
        );
        // Wide open, not stopped down.
        expect_that!(p.vignetting.as_ref().unwrap()[STEPS], near(0.6, 1e-5));
        // A smaller sensor sees less far out.
        let small = Shooting {
            crop_factor: 3.0,
            ..SHOT
        };
        let p = LensProfile::from_lensfun(DATABASE, "20-50mm f/4", small, (300, 200)).unwrap();
        expect_that!(
            p.distortion.as_ref().unwrap()[1][STEPS],
            near(bend(r / 2.0), 1e-5)
        );
        let other = LensProfile::from_lensfun(DATABASE, "85mm", SHOT, (300, 200));
        expect_that!(other, err(anything()));
    }

    #[gtest]
    fn an_lcp_profile_is_read_in_either_way_of_writing_it() {
        let lcp = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF
          xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"
          xmlns:photoshop="http://ns.adobe.com/photoshop/1.0/"
          xmlns:stCamera="http://ns.adobe.com/photoshop/1.0/camera-profile">
          <rdf:Description><photoshop:CameraProfiles><rdf:Seq><rdf:li><rdf:Description
            stCamera:LensPrettyName="Zoom" stCamera:FocalLength="35" stCamera:ApertureValue="4">
            <stCamera:PerspectiveModel><rdf:Description stCamera:FocalLengthX="1.5"
              stCamera:RadialDistortParam1="-0.1" stCamera:RadialDistortParam2="0.02">
              <stCamera:ChromaticRedModel stCamera:ScaleFactor="1.001"/>
              <stCamera:VignetteModel><stCamera:VignetteModelParam1>-0.8</stCamera:VignetteModelParam1>
              </stCamera:VignetteModel></rdf:Description></stCamera:PerspectiveModel>
          </rdf:Description></rdf:li></rdf:Seq></photoshop:CameraProfiles></rdf:Description>
          </rdf:RDF></x:xmpmeta>"#;
        let p = LensProfile::from_lcp(lcp, SHOT, (300, 200)).unwrap();
        expect_that!(p.name, eq("Zoom"));
        let r2 = (300f32.hypot(200.0) / 2.0 / (1.5 * 300.0)).powi(2);
        let green = 1.0 - 0.1 * r2 + 0.02 * r2 * r2;
        let [red, g, _] = p.distortion.as_ref().unwrap();
        expect_that!(g[STEPS], near(green, 1e-5));
        expect_that!(red[STEPS], near(green * 1.001, 1e-5));
        expect_that!(
            p.vignetting.as_ref().unwrap()[STEPS],
            near(1.0 - 0.8 * r2, 1e-5)
        );
        expect_that!(
            LensProfile::from_lcp("<a/>", SHOT, (300, 200)),
            err(anything())
        );
    }

    /// A lens over the whole of a picture 3000 x 2000, with nothing but `profile`.
    fn lens(profile: &LensProfile) -> Lens {
        let one = crate::Rgb8 {
            width: 1,
            height: 1,
            pixels: vec![0; 3],
        };
        let mut raw = crate::rendered::linear(&one, 1);
        (raw.crop, raw.active_area) = ((0, 0, 3000, 2000), (0, 0, 3000, 2000));
        Lens::new(&raw, Some(profile), &OpticsParams::default())
    }

    /// What a straight picture shows is where the fisheye's own formula says that direction went,
    /// with no edge of it empty and none of the short side lost.
    #[gtest]
    fn a_fisheyes_lines_are_straightened() {
        type Angle = fn(f64) -> f64;
        // The angle of light found so far out, in focal lengths: each formula solved for it.
        let all: [(Projection, &str, Angle); 5] = [
            (Projection::Equidistant, "fisheye", |r| r),
            (Projection::Equisolid, "equisolid", |r| {
                2.0 * (r / 2.0).asin()
            }),
            (Projection::Orthographic, "orthographic", f64::asin),
            (Projection::Stereographic, "stereographic", |r| {
                2.0 * (r / 2.0).atan()
            }),
            (Projection::Thoby, "fisheye_thoby", |r| {
                (r / 1.47).asin() / 0.713
            }),
        ];
        let shot = |focal_length| Shooting {
            focal_length,
            crop_factor: 1.0,
            ..SHOT
        };
        let half = 3000f64.hypot(2000.0) / 2.0;
        let flat = LensProfile {
            name: String::new(),
            distortion: None,
            vignetting: None,
        };
        for (projection, name, angle) in all {
            let focal = 16.0 / 21.6333 * half;
            let profile = flat
                .clone()
                .straightened(projection, shot(16.0), (300, 200));
            let profile = profile.unwrap();
            let lens = lens(&profile);
            expect_that!(lens.zoom, near(1.0, 0.01), "{name}");
            // In the middle of the long side the picture ends where the fisheye's does.
            let [_, y] = lens.source(1, [1500.0, 0.0]);
            expect_that!(y, near(0.0, 0.7), "{name}");
            // By direction, x and y over z: a straight picture's are even steps.
            let seen = |x: f64, y: f64| {
                let [x, y] = lens.source(1, [x, y]);
                let [x, y] = [x - 1500.0, y - 1000.0];
                let r = x.hypot(y).max(1e-9);
                let to = angle(r / focal).tan() / r;
                [x * to, y * to]
            };
            let step = seen(1501.0, 1000.0)[0];
            for (x, y) in [(200.0, 300.0), (2900.0, 50.0), (1500.0, 1800.0), (5.0, 5.0)] {
                let [across, down] = seen(x, y);
                expect_that!(across / step, near(x - 1500.0, 1.0), "{name} {x} {y}");
                expect_that!(down / step, near(y - 1000.0, 1.0), "{name} {x} {y}");
            }

            // Lensfun's file by its type, and one with a bend and the length measured.
            let file = |inside: &str| {
                format!(
                    "<lensdatabase><lens><model>Z</model><type>{name}</type><cropfactor>1</cropfactor>\
                     <calibration>{inside}</calibration></lens></lensdatabase>"
                )
            };
            let of = |inside: &str, focal| {
                LensProfile::straight_from_lensfun(&file(inside), "Z", shot(focal), (300, 200))
            };
            let green = |p: LensProfile| p.distortion.unwrap()[1].clone();
            expect_that!(green(of("", 16.0).unwrap()), eq(&green(profile)));
            let bend = r#"<distortion model="poly3" focal="16" k1="0.02""#;
            let bent = green(of(&format!("{bend}/>"), 16.0).unwrap());
            let real = format!(r#"{bend} real-focal="15.68"/>"#);
            for (a, b) in bent.iter().zip(&green(of(&real, 16.0).unwrap())) {
                expect_that!(*a, near(*b, 1e-5));
            }
            // Left as a fisheye's unless asked.
            let left = LensProfile::from_lensfun(&file(""), "Z", shot(16.0), (300, 200));
            expect_that!(left.unwrap().distortion, none());
        }
        for focal in [0.0, f32::NAN, f32::INFINITY, -8.0] {
            let none = flat
                .clone()
                .straightened(Projection::Equisolid, shot(focal), (3, 2));
            expect_that!(none, err(anything()), "{focal}");
        }
        // One that sees half the world on every side shows its middle at half its size.
        let whole = flat.straightened(Projection::Equisolid, shot(8.0), (300, 200));
        expect_that!(whole.unwrap().distortion.unwrap()[1][0], near(2.0, 1e-3));
    }

    /// Adobe's fisheye model goes by the angle.
    #[gtest]
    fn an_lcps_fisheye_is_straightened() {
        let file = r#"<x><CameraProfiles><Seq><li FocalLength="35"><FisheyeModel
            FocalLengthX="0.45" RadialDistortParam1="0.02" RadialDistortParam2="-0.01">
            <ChromaticRedModel ScaleFactor="1.002"/></FisheyeModel></li></Seq></CameraProfiles></x>"#;
        let p = LensProfile::from_lcp(file, SHOT, (300, 200)).unwrap();
        let red = p.distortion.as_ref().unwrap()[0][0] / p.distortion.as_ref().unwrap()[1][0];
        expect_that!(red, near(1.002, 1e-5));
        let lens = lens(&p);
        expect_that!(lens.zoom, near(1.0, 0.01));
        // The angle from where it was found, by steps.
        let focal = 0.45 * 3000.0;
        let angle = |r: f64| {
            let mut a = r / focal;
            for _ in 0..50 {
                a = r / focal / (1.0 + a * a * (0.02 - 0.01 * a * a));
            }
            a
        };
        let seen = |x: f64| angle(lens.source(1, [1500.0 + x, 1000.0])[0] - 1500.0).tan();
        for x in [300.0, 900.0, 1490.0] {
            expect_that!(seen(x) / seen(1.0), near(x, 1.0));
        }
    }

    #[gtest]
    fn a_profile_that_folds_the_picture_is_refused() {
        let folds = DATABASE.replace(r#"b="-0.03""#, r#"b="-3""#);
        let p = LensProfile::from_lensfun(&folds, "20-50mm f/4", SHOT, (300, 200));
        expect_that!(p, err(anything()));
    }

    /// Of several entries for a lens, that of the nearest sensor no smaller than the camera's.
    #[gtest]
    fn the_nearest_sensors_entry_is_taken() {
        let entry = |crop: &str, k: &str| {
            format!(
                r#"<lens><maker>M</maker><model>Z</model>{crop}<calibration>
                <distortion model="poly3" focal="35" k1="{k}"/></calibration></lens>"#
            )
        };
        let sized = |crop: f32, k| entry(&format!("<cropfactor>{crop}</cropfactor>"), k);
        let of = |entries: &[String]| {
            let file = format!("<lensdatabase>{}</lensdatabase>", entries.concat());
            let p = LensProfile::from_lensfun(&file, "Z", SHOT, (300, 200)).unwrap();
            p.distortion.unwrap()[1][0]
        };
        // In the middle a poly3's scale is 1 - k1.
        let (one, near_by, small) = (sized(1.0, "0.1"), sized(1.4, "0.2"), sized(2.0, "0.3"));
        for all in [
            [one.clone(), near_by.clone(), small.clone()],
            [small.clone(), near_by.clone(), one.clone()],
        ] {
            expect_that!(of(&all), near(0.8, 1e-6));
        }
        expect_that!(of(&[small.clone(), one.clone()]), near(0.9, 1e-6));
        expect_that!(of(&[one, small.clone()]), near(0.9, 1e-6));
        // One that does not say is of a full frame; a twentieth smaller is as good as the same.
        expect_that!(of(&[small, entry("", "0.4")]), near(0.6, 1e-6));
        expect_that!(
            of(&[sized(1.0, "0.1"), sized(1.56, "0.2")]),
            near(0.8, 1e-6)
        );
    }

    /// Lensfun's three models of distortion and one of light, by their formulas.
    #[gtest]
    fn every_lensfun_model_is_its_formula() {
        let of = |inside: &str| {
            let file = format!(
                "<lensdatabase><lens><model>Z</model><cropfactor>1.5</cropfactor>\
                 <calibration>{inside}</calibration></lens></lensdatabase>"
            );
            LensProfile::from_lensfun(&file, "Z", SHOT, (300, 200)).unwrap()
        };
        let corner = 300f32.hypot(200.0) / 200.0;
        for i in [0, STEPS / 2, STEPS] {
            let part = i as f32 / STEPS as f32;
            let r = part * corner;
            let p = of(r#"<distortion model="poly3" focal="35" k1="0.03"/>"#);
            let [red, green, _] = p.distortion.unwrap();
            expect_that!(green[i], near(1.0 - 0.03 + 0.03 * r * r, 1e-5));
            expect_that!(red[i], eq(green[i]));
            let p = of(r#"<distortion model="poly5" focal="35" k1="0.03" k2="-0.004"/>"#);
            let want = 1.0 + 0.03 * r.powi(2) - 0.004 * r.powi(4);
            expect_that!(p.distortion.unwrap()[1][i], near(want, 1e-5));
            // Colours alone, without a bend.
            let p = of(r#"<tca model="linear" focal="35" kr="1.001" kb="0.998"/>"#);
            let [red, green, blue] = p.distortion.unwrap().map(|t| t[i]);
            expect_that!((green, p.vignetting), eq(&(1.0, None)));
            expect_that!((red, blue), eq((1.001, 0.998)));
            let p = of(r#"<vignetting model="pa" focal="35" k1="-0.3" k2="0.1" k3="-0.05"/>"#);
            expect_that!(p.distortion, none());
            let want = 1.0 - 0.3 * part.powi(2) + 0.1 * part.powi(4) - 0.05 * part.powi(6);
            expect_that!(p.vignetting.unwrap()[i], near(want, 1e-5));
        }
    }

    /// What was measured nearest to the shot's aperture and distance counts.
    #[gtest]
    fn light_is_as_measured_nearest_the_shot() {
        let point = |aperture: f32, distance: f32, k: f32| {
            format!(
                r#"<vignetting model="pa" focal="35" aperture="{aperture}" distance="{distance}" k1="{k}"/>"#
            )
        };
        let all = [
            point(2.8, 10.0, -0.1),
            point(4.0, 0.5, -0.2),
            point(4.0, 8.0, -0.3),
            point(5.6, 10.0, -0.4),
        ];
        let of = |all: &[String], aperture, distance| {
            let file = format!(
                "<lensdatabase><lens><model>Z</model><cropfactor>1.5</cropfactor>\
                 <calibration>{}</calibration></lens></lensdatabase>",
                all.concat()
            );
            let shot = Shooting {
                aperture,
                distance,
                ..SHOT
            };
            let p = LensProfile::from_lensfun(&file, "Z", shot, (300, 200)).unwrap();
            p.vignetting.unwrap()[STEPS]
        };
        for (aperture, distance, light) in [
            (2.8, 10.0, 0.9),
            (4.0, 0.5, 0.8),
            (4.0, 10.0, 0.7),
            (4.2, 100.0, 0.7),
            (5.6, 10.0, 0.6),
            (22.0, 10.0, 0.6),
        ] {
            expect_that!(
                of(&all, aperture, distance),
                near(light, 1e-5),
                "{aperture} {distance}"
            );
        }
    }

    /// The bend of an LCP's red and blue is of green's bent image, and light by its own length.
    #[gtest]
    fn an_lcps_sides_go_by_greens_image() {
        let item = |focal: u32, aperture: u32, away: &str, by: f32| {
            format!(
                r#"<li FocalLength="{focal}" ApertureValue="{aperture}" FocusDistance="{away}">
                <PerspectiveModel FocalLengthX="1.5">
                <ChromaticGreenModel FocalLengthX="1.0" RadialDistortParam1="{by}"/>
                <ChromaticRedModel ScaleFactor="1.002" RadialDistortParam1="0.01" RadialDistortParam2="0.02" RadialDistortParam3="0.03"/>
                <ChromaticBlueModel ScaleFactor="0.997" RadialDistortParam1="-0.04"/>
                <VignetteModel FocalLengthX="2.0" VignetteModelParam1="-0.5"/>
                </PerspectiveModel></li>"#
            )
        };
        let of = |items: &str, shot| {
            let file = format!("<x><CameraProfiles><Seq>{items}</Seq></CameraProfiles></x>");
            LensProfile::from_lcp(&file, shot, (300, 200)).unwrap()
        };
        let p = of(&item(35, 4, "10", -0.1), SHOT);
        let half = 300f32.hypot(200.0) / 2.0 / 300.0;
        let [red, green, blue] = p.distortion.unwrap().map(|t| t[STEPS]);
        let want = 1.0 - 0.1 * half * half;
        expect_that!(green, near(want, 1e-5));
        let r2 = (half * want).powi(2);
        let side = 1.0 + 0.01 * r2 + 0.02 * r2 * r2 + 0.03 * r2.powi(3);
        expect_that!(red, near(want * 1.002 * side, 1e-5));
        expect_that!(blue, near(want * 0.997 * (1.0 - 0.04 * r2), 1e-5));
        let light = 1.0 - 0.5 * (half / 2.0).powi(2);
        expect_that!(p.vignetting.unwrap()[STEPS], near(light, 1e-5));
        // f/4 is 4 stops from f/1; a metre and a half is nearer to one metre than to two.
        let items = [
            item(35, 4, "1", -0.1),
            item(35, 4, "2", -0.2),
            item(35, 8, "1.5", -0.3),
        ];
        let close = |distance, aperture| {
            let shot = Shooting {
                distance,
                aperture,
                ..SHOT
            };
            let bend = of(&items.concat(), shot).distortion.unwrap()[1][STEPS];
            ((bend - 1.0) / half / half * 100.0).round()
        };
        expect_that!(close(1.0, 4.0), eq(-10.0));
        expect_that!(close(2.0, 4.0), eq(-20.0));
        expect_that!(close(100.0, 4.0), eq(-20.0));
        expect_that!(close(1.5, 16.0), eq(-30.0));
    }

    /// Of several focal lengths, the nearest on either side.
    #[gtest]
    fn numbers_come_from_the_nearest_focal_lengths() {
        let points = [(20, 0.05), (28, 0.01), (42, 0.03), (70, 0.06), (24, 0.04)];
        let points = points
            .map(|(focal, k)| format!(r#"<distortion model="poly3" focal="{focal}" k1="{k}"/>"#));
        let file = format!(
            "<lensdatabase><lens><model>Z</model><cropfactor>1.5</cropfactor>\
             <calibration>{}</calibration></lens></lensdatabase>",
            points.concat()
        );
        let p = LensProfile::from_lensfun(&file, "Z", SHOT, (300, 200)).unwrap();
        // Halfway from 28 to 42; in the middle a poly3's scale is 1 - k1.
        expect_that!(p.distortion.unwrap()[1][0], near(0.98, 1e-6));
    }

    /// A sensor a twentieth smaller is still as good, whatever others are as near.
    #[gtest]
    fn a_sensor_a_twentieth_smaller_is_none() {
        let entry = |crop: &str, k: &str| {
            format!(
                r#"<lens><model>Z</model><cropfactor>{crop}</cropfactor><calibration>
                <distortion model="poly3" focal="35" k1="{k}"/></calibration></lens>"#
            )
        };
        let entries = [entry("1.05", "0.1"), entry("0.9", "0.2")].concat();
        let file = format!("<lensdatabase>{entries}</lensdatabase>");
        let full = Shooting {
            crop_factor: 1.0,
            ..SHOT
        };
        let p = LensProfile::from_lensfun(&file, "Z", full, (300, 200)).unwrap();
        expect_that!(p.distortion.unwrap()[1][0], near(0.9, 1e-6));
    }

    /// Apertures are told apart by the stop in both kinds of file.
    #[gtest]
    fn the_nearest_aperture_is_taken() {
        let shot = Shooting {
            aperture: 8.0,
            ..SHOT
        };
        let points = [(4, "-0.1"), (5, "-0.2"), (8, "-0.3"), (16, "-0.4")];
        let points = points.map(|(aperture, k)| {
            format!(
                r#"<vignetting model="pa" focal="35" aperture="{aperture}" distance="10" k1="{k}"/>"#
            )
        });
        let file = format!(
            "<lensdatabase><lens><model>Z</model><cropfactor>1.5</cropfactor>\
             <calibration>{}</calibration></lens></lensdatabase>",
            points.concat()
        );
        let p = LensProfile::from_lensfun(&file, "Z", shot, (300, 200)).unwrap();
        expect_that!(p.vignetting.unwrap()[STEPS], near(0.7, 1e-5));
        // In an LCP by APEX: f/8 is 6 stops from f/1.
        let item = |stops: u32, by: f32| {
            format!(
                r#"<li FocalLength="35" ApertureValue="{stops}" FocusDistance="10">
                <PerspectiveModel FocalLengthX="1" ChromaticGreenModel="">
                <VignetteModel VignetteModelParam1="{by}"/></PerspectiveModel></li>"#
            )
        };
        let items = [item(4, -0.1), item(5, -0.2), item(6, -0.3), item(7, -0.4)].concat();
        let file = format!("<x><CameraProfiles><Seq>{items}</Seq></CameraProfiles></x>");
        let p = LensProfile::from_lcp(&file, shot, (300, 200)).unwrap();
        let r2 = (300f32.hypot(200.0) / 2.0 / 300.0).powi(2);
        expect_that!(p.vignetting.unwrap()[STEPS], near(1.0 - 0.3 * r2, 1e-5));
    }

    /// A length of nothing is none: neither the bend nor the light is then known.
    #[gtest]
    fn a_model_without_a_length_is_left_out() {
        let of = |main: &str, light: &str| {
            let file = format!(
                r#"<x><CameraProfiles><Seq><li FocalLength="35" ApertureValue="4">
                <PerspectiveModel {main} RadialDistortParam1="-0.1">
                <VignetteModel {light} VignetteModelParam1="-0.5"/></PerspectiveModel></li>
                </Seq></CameraProfiles></x>"#
            );
            LensProfile::from_lcp(&file, SHOT, (300, 200))
                .map(|p| (p.distortion.is_some(), p.vignetting.is_some()))
        };
        let (none, one) = (r#"FocalLengthX="0""#, r#"FocalLengthX="1""#);
        expect_that!(of(one, ""), ok(eq(&(true, true))));
        expect_that!(of(none, one), ok(eq(&(false, true))));
        expect_that!(of(one, none), ok(eq(&(true, false))));
        expect_that!(of(none, none), ok(eq(&(false, false))));
    }
}
