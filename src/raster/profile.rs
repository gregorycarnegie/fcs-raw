//! What a finished picture's numbers mean: its curves and its primaries, from an ICC profile or
//! from what its file says.

use super::{srgb_of_xyz, to_srgb};
use crate::develop::color::{self, Matrix};
use crate::develop::hdr;
use crate::{Error, Result};

/// The white every ICC profile is under, whatever its device's was: D50, by ICC's own numbers.
const WHITE: [f32; 3] = [0.9642, 1.0, 0.8249];

/// How a sample, 0 to 1, becomes light.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Curve {
    Srgb,
    Linear,
    /// Light is this power of it.
    Power(f32),
    /// Light at even steps.
    Table(Vec<f32>),
    /// ICC's parametric curve: from `d` on `(a v + b)^g + e`, and `c v + f` under it.
    Parts {
        g: f32,
        a: f32,
        b: f32,
        c: f32,
        d: f32,
        e: f32,
        f: f32,
    },
    /// BT.2100's, where 1 is the light of paper white.
    Pq,
    /// Each channel as it is: its light takes all three.
    Hlg,
}

impl Curve {
    pub(super) fn light(&self, v: f32) -> f32 {
        // Floats of a wide picture may be under 0 or over 1.
        let odd = |f: &dyn Fn(f32) -> f32| if v < 0.0 { -f(-v) } else { f(v) };
        match self {
            Self::Srgb => odd(&color::srgb_decode),
            Self::Linear => v,
            Self::Power(g) => odd(&|v| v.powf(*g)),
            Self::Table(t) => odd(&|v| {
                let last = t.len() - 1;
                let at = v * last as f32;
                let i = (at as usize).min(last - 1);
                t[i] + (t[i + 1] - t[i]) * (at - i as f32)
            }),
            Self::Parts {
                g,
                a,
                b,
                c,
                d,
                e,
                f,
            } => odd(&|v| match v >= *d {
                true => (a * v + b).max(0.0).powf(*g) + e,
                false => c * v + f,
            }),
            Self::Pq => hdr::from_pq(v.clamp(0.0, 1.0)),
            Self::Hlg => v,
        }
    }
}

/// How a picture's samples become linear light of sRGB's primaries.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Colour {
    pub curves: [Curve; 3],
    /// `None` where they are sRGB's.
    pub to_srgb: Option<Matrix>,
}

/// Whether `m` changes nothing that counts: profiles round their numbers, and a picture in sRGB's
/// own is to come back as it was.
fn is_plain(m: &Matrix) -> bool {
    let off = (0..3).flat_map(|i| (0..3).map(move |j| (m[i][j] - color::IDENTITY[i][j]).abs()));
    off.fold(0.0, f32::max) < 0.003
}

impl Colour {
    pub(super) fn srgb() -> Self {
        Self::of(Curve::Srgb)
    }

    /// sRGB's primaries by `curve`.
    pub(super) fn of(curve: Curve) -> Self {
        Self {
            curves: [curve.clone(), curve.clone(), curve],
            to_srgb: None,
        }
    }

    pub(super) fn with(curve: Curve, primaries: [[f32; 2]; 3], white: [f32; 3]) -> Self {
        Self {
            to_srgb: Some(to_srgb(primaries, white)).filter(|m| !is_plain(m)),
            ..Self::of(curve)
        }
    }

    pub(super) fn is_srgb(&self) -> bool {
        let near = |c: &Curve| {
            let off = |i: u8| {
                let v = f32::from(i) / 32.0;
                (c.light(v) - color::srgb_decode(v)).abs()
            };
            // The curve by another name: a table of it, or its own parts.
            *c == Curve::Srgb || *c != Curve::Hlg && (0..=32).all(|i| off(i) < 2e-4)
        };
        self.to_srgb.is_none() && self.curves.iter().all(near)
    }

    /// What the ICC profile `icc` says of a picture with so many `channels`. One of the other kind
    /// says nothing, and the picture is taken as sRGB.
    pub(super) fn of_icc(icc: &[u8], channels: usize) -> Result<Self> {
        let damaged = || Error::from("picture's ICC profile is damaged");
        let u32_at = |at: usize| Some(u32::from_be_bytes(*icc.get(at..)?.first_chunk::<4>()?));
        let fixed = |at: usize| Some(u32_at(at)? as i32 as f32 / 65536.0);
        let grey = match icc.get(16..20).ok_or_else(damaged)? {
            b"GRAY" => true,
            b"RGB " => false,
            _ => return Ok(Self::srgb()),
        };
        if grey != (channels == 1) {
            return Ok(Self::srgb());
        }
        let count = u32_at(128).ok_or_else(damaged)?.min(1000) as usize;
        let find = |name: &[u8; 4]| {
            let entry = (0..count).map(|i| 132 + 12 * i);
            let at = entry
                .into_iter()
                .find(|&at| icc.get(at..at + 4) == Some(name))?;
            Some(u32_at(at + 4)? as usize)
        };
        let curve = |name: &[u8; 4]| -> Result<Option<Curve>> {
            let Some(at) = find(name) else {
                return Ok(None);
            };
            read_curve(icc, at).ok_or_else(damaged).map(Some)
        };
        if grey {
            let curve = curve(b"kTRC")?.ok_or_else(damaged)?;
            return Ok(Self::of(curve));
        }
        let place = |name| {
            let at = find(name)?;
            Some([fixed(at + 8)?, fixed(at + 12)?, fixed(at + 16)?])
        };
        let columns = [place(b"rXYZ"), place(b"gXYZ"), place(b"bXYZ")];
        let curves = [curve(b"rTRC")?, curve(b"gTRC")?, curve(b"bTRC")?];
        let ([Some(r), Some(g), Some(b)], [Some(cr), Some(cg), Some(cb)]) = (columns, curves)
        else {
            return Err(Error::Unsupported(
                "picture's ICC profile goes by tables, not by curves and primaries".into(),
            ));
        };
        let to_xyz = [0, 1, 2].map(|i| [r[i], g[i], b[i]]);
        color::inverse(&to_xyz).ok_or_else(damaged)?;
        let to_srgb = srgb_of_xyz(&to_xyz, WHITE);
        Ok(Self {
            curves: [cr, cg, cb],
            to_srgb: Some(to_srgb).filter(|m| !is_plain(m)),
        })
    }
}

/// The curve at `at` of a profile.
fn read_curve(icc: &[u8], at: usize) -> Option<Curve> {
    let tag = icc.get(at..)?;
    let u16_at = |at: usize| Some(u16::from_be_bytes(*tag.get(at..)?.first_chunk::<2>()?));
    let fixed = |at: usize| {
        let v = i32::from_be_bytes(*tag.get(at..)?.first_chunk::<4>()?);
        Some(v as f32 / 65536.0)
    };
    match tag.get(..4)? {
        b"curv" => {
            let count = u32::from_be_bytes(*tag.get(8..)?.first_chunk::<4>()?) as usize;
            Some(match count {
                0 => Curve::Linear,
                1 => Curve::Power(f32::from(u16_at(12)?) / 256.0),
                _ => {
                    let table = tag.get(12..)?.get(..count.checked_mul(2)?)?;
                    let light = |v: &[u8; 2]| f32::from(u16::from_be_bytes(*v)) / 65535.0;
                    Curve::Table(table.as_chunks::<2>().0.iter().map(light).collect())
                }
            })
        }
        b"para" => {
            let kind = u16_at(8)?;
            let n = [1, 3, 4, 5, 7].get(usize::from(kind)).copied()?;
            let mut p = [0.0; 7];
            for (i, p) in p.iter_mut().enumerate().take(n) {
                *p = fixed(12 + 4 * i)?;
            }
            let [g, a, b, c, d, e, f] = p;
            // Of the second and third kinds the straight part is level, and starts where the
            // power's does.
            let level = |under: f32| Curve::Parts {
                g,
                a,
                b,
                c: 0.0,
                d: if a != 0.0 { -b / a } else { 0.0 },
                e: under,
                f: under,
            };
            Some(match kind {
                0 => Curve::Power(g),
                1 => level(0.0),
                2 => level(c),
                _ => Curve::Parts {
                    g,
                    a,
                    b,
                    c,
                    d,
                    e,
                    f,
                },
            })
        }
        _ => None,
    }
}
