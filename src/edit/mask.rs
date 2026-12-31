//! Masks: which part of a picture a local edit changes, by gradients, brush strokes and ranges
//! of brightness and hue. Places are fractions of the upright frame ([`super::FrameParams`]), so a
//! mask is on the same part of the scene at any size and under any crop.

use super::curve::smooth;
use crate::{Error, Result};
use serde::{Deserialize, Serialize};

/// Part of a picture, by shapes one after another and then ranges.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[non_exhaustive]
pub struct Mask {
    /// Where, each shape combined with those before it. None is the whole picture.
    pub shapes: Vec<Shape>,
    /// Only pixels about as bright.
    pub luminance: Option<LuminanceRange>,
    /// Only pixels about this hue.
    pub hue: Option<HueRange>,
    /// Everything else instead.
    pub invert: bool,
    /// How much of the edit the mask gives at most: 0 to 1.
    pub amount: f32,
}

impl Default for Mask {
    fn default() -> Self {
        Self {
            shapes: Vec::new(),
            luminance: None,
            hue: None,
            invert: false,
            amount: 1.0,
        }
    }
}

/// A place: across, then down, as fractions of the upright frame's width and height.
pub type Place = [f32; 2];

/// A shape and how it joins those before it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Shape {
    /// How it joins those before it. The first starts from nothing, or from everything if it is
    /// to intersect or subtract.
    #[serde(default)]
    pub join: Join,
    /// Its outline.
    pub kind: Kind,
}

/// How a [`Shape`] joins those before it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Join {
    /// Either.
    #[default]
    Add,
    /// Not it.
    Subtract,
    /// Both.
    Intersect,
}

/// A [`Shape`]'s outline.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
#[non_exhaustive]
pub enum Kind {
    /// All before the line through `from` at right angles to the way to `to`, less and less on
    /// that way, nothing past `to`.
    Linear {
        /// Where the edit starts to fade.
        from: Place,
        /// Where it has.
        to: Place,
    },
    /// Inside an ellipse.
    Radial {
        /// Its centre.
        centre: Place,
        /// Its half width and half height, as fractions of the frame's width and height.
        radii: Place,
        /// Degrees it is turned by, clockwise.
        #[serde(default)]
        angle: f32,
        /// How much of the way from its edge to its centre the edit fades over: 0 to 1.
        feather: f32,
    },
    /// Along a brush's stroke.
    Brush {
        /// The places it went through.
        points: Vec<Place>,
        /// Its radius as a fraction of the frame's longer side.
        radius: f32,
        /// How much of the radius it fades over: 0 to 1.
        feather: f32,
    },
    /// Along a stroke that is laid on more thickly in some places than in others, as a brush whose flow
    /// or pressure changes does.
    Airbrush {
        /// The places it went through.
        points: Vec<Place>,
        /// How much of the edit each of them gives, 0 to 1, evenly from one to the next: as many as
        /// there are places.
        flow: Vec<f32>,
        /// As [`Kind::Brush`]'s.
        radius: f32,
        /// As [`Kind::Brush`]'s.
        feather: f32,
    },
    /// Inside a polygon, or a line drawn around something by hand. Where it crosses itself, what is
    /// inside an odd number of times.
    Polygon {
        /// Its corners. The last joins the first.
        points: Vec<Place>,
        /// How far in from its edge the edit fades, as a fraction of the frame's longer side.
        feather: f32,
    },
    /// By an [`Alpha`] given to the editor under this name, such as one that another program
    /// made of a face or the sky: [`Editor::set_alpha`](super::Editor::set_alpha).
    Alpha {
        /// Its name.
        name: String,
    },
}

/// A mask as a picture of its own, laid over the whole upright frame ([`super::FrameParams`])
/// whatever its size: how much of the edit each place gets, 0 to 1, evenly between its pixels.
#[derive(Clone, Debug, PartialEq)]
pub struct Alpha {
    width: usize,
    height: usize,
    data: Vec<f32>,
}

impl Alpha {
    /// `data` is row by row. Refuses a size it does not fill, and numbers not in 0 to 1.
    pub fn new(width: usize, height: usize, data: Vec<f32>) -> Result<Self> {
        let whole = width > 0 && height > 0 && width.checked_mul(height) == Some(data.len());
        if !whole || !data.iter().all(|v| (0.0..=1.0).contains(v)) {
            return Err(Error::Inconsistent(format!(
                "mask of {} values is not {width} x {height} numbers from 0 to 1",
                data.len()
            )));
        }
        Ok(Self {
            width,
            height,
            data,
        })
    }

    pub(super) fn fingerprint(&self) -> String {
        let mut hash = super::Fingerprint::default();
        hash.text(&format!("{} {}", self.width, self.height));
        hash.floats(&self.data);
        hash.done()
    }

    pub(super) fn at(&self, [x, y]: Place) -> f32 {
        // Its pixels' middles are half a pixel in; past the outermost it is held.
        let along = |v: f32, n: usize| {
            let v = (v * n as f32 - 0.5).clamp(0.0, (n - 1) as f32);
            let i = (v as usize).min(n - 1);
            (i, (i + 1).min(n - 1), v - i as f32)
        };
        let ((x0, x1, fx), (y0, y1, fy)) = (along(x, self.width), along(y, self.height));
        let row = |y: usize| {
            let row = &self.data[y * self.width..][..self.width];
            row[x0] + (row[x1] - row[x0]) * fx
        };
        row(y0) + (row(y1) - row(y0)) * fy
    }
}

/// The [`Alpha`]s an editor was given, by name.
pub(crate) type Alphas = Vec<(String, Alpha)>;

/// Pixels of a range of brightness: as sRGB's curve encodes the scene's light, after white
/// balance and exposure.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LuminanceRange {
    /// The darkest taken whole: 0 to 1.
    pub least: f32,
    /// The brightest taken whole. 1 takes all that is brighter too.
    pub most: f32,
    /// How far past them it fades.
    pub feather: f32,
}

/// Pixels of a range of hues of the scene's light in Oklab: see [`super::Tint::hue`].
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HueRange {
    /// The middle hue, in degrees.
    pub hue: f32,
    /// Degrees either side taken whole.
    pub width: f32,
    /// Degrees past them it fades over.
    pub feather: f32,
}

impl Mask {
    /// Whether its numbers are within their ranges.
    pub(crate) fn is_usable(&self) -> bool {
        let part = |v: f32| (0.0..=1.0).contains(&v);
        // Shapes may start outside the picture.
        let place = |p: &Place| p.iter().all(|v| (-8.0..=8.0).contains(v));
        let shape = |s: &Shape| match &s.kind {
            Kind::Linear { from, to } => place(from) && place(to),
            Kind::Radial {
                centre,
                radii,
                angle,
                feather,
            } => {
                place(centre)
                    && radii.iter().all(|r| (1e-5..=8.0).contains(r))
                    && (-360.0..=360.0).contains(angle)
                    && part(*feather)
            }
            Kind::Brush {
                points,
                radius,
                feather,
            } => {
                points.len() <= MAX_POINTS
                    && points.iter().all(place)
                    && (1e-5..=1.0).contains(radius)
                    && part(*feather)
            }
            Kind::Airbrush {
                points,
                flow,
                radius,
                feather,
            } => {
                points.len() <= MAX_POINTS
                    && points.iter().all(place)
                    && flow.len() == points.len()
                    && flow.iter().all(|v| part(*v))
                    && (1e-5..=1.0).contains(radius)
                    && part(*feather)
            }
            Kind::Polygon { points, feather } => {
                points.len() <= MAX_POINTS && points.iter().all(place) && part(*feather)
            }
            Kind::Alpha { .. } => true,
        };
        let luminance = self
            .luminance
            .is_none_or(|r| part(r.least) && part(r.most) && r.least <= r.most && part(r.feather));
        let hue = self.hue.is_none_or(|r| {
            let angles = [r.hue.abs(), r.width, r.feather];
            angles.iter().all(|v| (0.0..=360.0).contains(v))
        });
        part(self.amount)
            && self.shapes.len() <= MAX_SHAPES
            && self.shapes.iter().all(shape)
            && luminance
            && hue
    }
}

/// The most shapes to a mask and places to a stroke.
const MAX_SHAPES: usize = 256;
const MAX_POINTS: usize = 1 << 16;

/// Numbers of a shape in [`Ready::numbers`].
pub(crate) const SHAPE: usize = 9;

/// Cells across and down a stroke's index.
const CELLS: usize = 64;

/// A [`Mask`] made ready for a frame of some size: distances are the same both ways in it.
pub(crate) struct Ready<'a> {
    mask: &'a Mask,
    /// The frame's width and height as fractions of its longer side.
    sides: [f32; 2],
    /// Per shape, for a stroke or a polygon: the segments (by their first point) that reach each cell.
    index: Vec<Option<Vec<Vec<u32>>>>,
    alphas: &'a [(String, Alpha)],
}

impl<'a> Ready<'a> {
    pub(crate) fn new(
        mask: &'a Mask,
        width: f32,
        height: f32,
        alphas: &'a [(String, Alpha)],
    ) -> Self {
        let longer = width.max(height);
        let sides = [width / longer, height / longer];
        let index = mask.shapes.iter().map(|s| match &s.kind {
            Kind::Brush { points, radius, .. } | Kind::Airbrush { points, radius, .. } => {
                Some(Self::cells(points, *radius, sides, false))
            }
            Kind::Polygon { points, feather } => {
                Some(Self::cells(points, feather.max(1e-6), sides, true))
            }
            _ => None,
        });
        Self {
            mask,
            sides,
            index: index.collect(),
            alphas,
        }
    }

    /// Of a closed line the last point's goes on to the first, and after the cells come their rows: the
    /// segments that each has, for a look along it.
    fn cells(points: &[Place], radius: f32, sides: [f32; 2], closed: bool) -> Vec<Vec<u32>> {
        let rows = if closed { CELLS } else { 0 };
        let mut cells = vec![Vec::new(); CELLS * CELLS + rows];
        for (i, a) in points.iter().enumerate() {
            let end = if closed { &points[0] } else { a };
            let b = points.get(i + 1).unwrap_or(end);
            let span = |k: usize| {
                let reach = radius / sides[k];
                let cell = |v: f32| ((v * CELLS as f32).max(0.0) as usize).min(CELLS - 1);
                cell(a[k].min(b[k]) - reach)..=cell(a[k].max(b[k]) + reach)
            };
            for row in span(1) {
                for column in span(0) {
                    cells[row * CELLS + column].push(i as u32);
                }
                if closed {
                    cells[CELLS * CELLS + row].push(i as u32);
                }
            }
        }
        cells
    }

    /// The numbers of each shape for [`super::stage`], or `None` if it has some that a shader does
    /// not know: strokes, and other programs' masks.
    pub(crate) fn numbers(&self) -> Option<Vec<[f32; SHAPE]>> {
        let scaled = |p: &Place| [p[0] * self.sides[0], p[1] * self.sides[1]];
        let shape = |s: &Shape| {
            let join = match s.join {
                Join::Add => 0.0,
                Join::Subtract => 1.0,
                Join::Intersect => 2.0,
            };
            match &s.kind {
                Kind::Linear { from, to } => {
                    let ([a, b], [c, d]) = (scaled(from), scaled(to));
                    Some([join, 0.0, a, b, c - a, d - b, 0.0, 0.0, 0.0])
                }
                Kind::Radial {
                    centre,
                    radii,
                    angle,
                    feather,
                } => {
                    let ([a, b], [c, d]) = (scaled(centre), scaled(radii));
                    let (sin, cos) = angle.to_radians().sin_cos();
                    Some([join, 1.0, a, b, c, d, sin, cos, *feather])
                }
                _ => None,
            }
        };
        self.mask.shapes.iter().map(shape).collect()
    }

    /// The frame's sides over its longer one.
    pub(crate) fn sides(&self) -> [f32; 2] {
        self.sides
    }

    /// How much of the edit the pixel at `at` gets, by its place alone.
    pub(crate) fn place(&self, at: Place) -> f32 {
        let scaled = |p: &Place| [p[0] * self.sides[0], p[1] * self.sides[1]];
        let here = scaled(&at);
        let first = self.mask.shapes.first();
        let mut weight: f32 = match first.map(|s| s.join) {
            Some(Join::Add) => 0.0,
            _ => 1.0,
        };
        for (shape, index) in self.mask.shapes.iter().zip(&self.index) {
            let own = match &shape.kind {
                Kind::Linear { from, to } => {
                    let (a, b) = (scaled(from), scaled(to));
                    let way = [b[0] - a[0], b[1] - a[1]];
                    let length = way[0] * way[0] + way[1] * way[1];
                    let along = (here[0] - a[0]) * way[0] + (here[1] - a[1]) * way[1];
                    match length > 0.0 {
                        true => 1.0 - smooth(along / length),
                        false => 0.0,
                    }
                }
                Kind::Radial {
                    centre,
                    radii,
                    angle,
                    feather,
                } => {
                    let c = scaled(centre);
                    let (dx, dy) = (here[0] - c[0], here[1] - c[1]);
                    let (sin, cos) = angle.to_radians().sin_cos();
                    let r = scaled(radii);
                    let (x, y) = ((dx * cos + dy * sin) / r[0], (dy * cos - dx * sin) / r[1]);
                    fade(x.hypot(y), *feather)
                }
                Kind::Brush {
                    points,
                    radius,
                    feather,
                } => {
                    let segments = reaching(index, at).map(|i| {
                        let next = points.get(i + 1).unwrap_or(&points[i]);
                        away(here, scaled(&points[i]), scaled(next)).0
                    });
                    fade(segments.fold(f32::INFINITY, f32::min) / radius, *feather)
                }
                Kind::Airbrush {
                    points,
                    flow,
                    radius,
                    feather,
                } => {
                    let segments = reaching(index, at).map(|i| {
                        let next = (i + 1).min(points.len() - 1);
                        let (far, t) = away(here, scaled(&points[i]), scaled(&points[next]));
                        fade(far / radius, *feather) * (flow[i] + (flow[next] - flow[i]) * t)
                    });
                    segments.fold(0.0, f32::max)
                }
                Kind::Polygon { points, feather } => {
                    let end = |i: usize| &points[(i + 1) % points.len()];
                    // Sides crossed on the way out to the left.
                    let row = index.iter().filter(|_| (0.0..=1.0).contains(&at[1]));
                    let row = row.flat_map(|index| {
                        &index[CELLS * CELLS + ((at[1] * CELLS as f32) as usize).min(CELLS - 1)]
                    });
                    let crossed = row.filter(|&&i| {
                        let (a, b) = (points[i as usize], end(i as usize));
                        (a[1] > at[1]) != (b[1] > at[1])
                            && at[0] > a[0] + (at[1] - a[1]) / (b[1] - a[1]) * (b[0] - a[0])
                    });
                    match crossed.count() % 2 == 1 {
                        true if *feather > 0.0 => {
                            let sides = reaching(index, at)
                                .map(|i| away(here, scaled(&points[i]), scaled(end(i))).0);
                            smooth(sides.fold(f32::INFINITY, f32::min) / feather)
                        }
                        inside => f32::from(u8::from(inside)),
                    }
                }
                // The editor refuses to render without it.
                Kind::Alpha { name } => {
                    let alpha = self.alphas.iter().find(|(n, _)| n == name);
                    alpha.map_or(0.0, |(_, alpha)| alpha.at(at))
                }
            };
            weight = match shape.join {
                Join::Add => weight.max(own),
                Join::Subtract => weight.min(1.0 - own),
                Join::Intersect => weight.min(own),
            };
        }
        weight
    }

    /// How much of the edit a pixel gets whose place gives it `weight`, whose encoded brightness
    /// is `luminance` and whose hue is `hue`, in degrees, the more surely the more `chroma`.
    pub(crate) fn weight(&self, weight: f32, luminance: f32, (hue, chroma): (f32, f32)) -> f32 {
        let mut weight = weight;
        if let Some(r) = &self.mask.luminance {
            let past = (r.least - luminance).max(match r.most < 1.0 {
                true => luminance - r.most,
                false => f32::NEG_INFINITY,
            });
            weight *= beyond(past, r.feather);
        }
        if let Some(r) = &self.mask.hue {
            let turn = (hue - r.hue).rem_euclid(360.0);
            let past = turn.min(360.0 - turn) - r.width;
            // Greys have no hue to be about.
            weight *= beyond(past, r.feather) * smooth(chroma / 0.04);
        }
        let weight = if self.mask.invert {
            1.0 - weight
        } else {
            weight
        };
        weight * self.mask.amount
    }
}

/// The segments of a stroke's index that are near `at`.
fn reaching(index: &Option<Vec<Vec<u32>>>, at: Place) -> impl Iterator<Item = usize> {
    let cell = |v: f32| ((v * CELLS as f32) as usize).min(CELLS - 1);
    let inside = at.iter().all(|v| (0.0..=1.0).contains(v));
    let near = index.iter().filter(move |_| inside);
    near.flat_map(move |index| &index[cell(at[1]) * CELLS + cell(at[0])])
        .map(|&i| i as usize)
}

/// How far `here` is from the segment from `a` to `b`, and how much of the way along it that is.
fn away(here: [f32; 2], a: [f32; 2], b: [f32; 2]) -> (f32, f32) {
    let way = [b[0] - a[0], b[1] - a[1]];
    let length = way[0] * way[0] + way[1] * way[1];
    let along = (here[0] - a[0]) * way[0] + (here[1] - a[1]) * way[1];
    let t = if length > 0.0 {
        (along / length).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let far = (here[0] - a[0] - way[0] * t).hypot(here[1] - a[1] - way[1] * t);
    (far, t)
}

/// 1 inside, 0 from 1 on, fading over the last `feather` of the way.
fn fade(distance: f32, feather: f32) -> f32 {
    match feather > 0.0 {
        true => smooth((1.0 - distance) / feather),
        false => f32::from(u8::from(distance < 1.0)),
    }
}

/// 1 up to 0, fading over `feather` past it.
fn beyond(past: f32, feather: f32) -> f32 {
    match feather > 0.0 {
        true => 1.0 - smooth(past / feather),
        false => f32::from(u8::from(past <= 0.0)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use googletest::prelude::*;
    use proptest::prelude::*;

    fn shape(join: Join, kind: Kind) -> Shape {
        Shape { join, kind }
    }

    fn circle(centre: Place, radii: Place, feather: f32) -> Kind {
        Kind::Radial {
            centre,
            radii,
            angle: 0.0,
            feather,
        }
    }

    fn at(mask: &Mask, place: Place) -> f32 {
        Ready::new(mask, 300.0, 200.0, &[]).place(place)
    }

    fn of(kind: Kind) -> Mask {
        Mask {
            shapes: vec![shape(Join::Add, kind)],
            ..Mask::default()
        }
    }

    /// Of the same flow all along, one is as the other is.
    #[gtest]
    fn an_airbrush_gives_as_much_as_it_flowed() {
        let points = vec![[0.2, 0.5], [0.8, 0.5], [0.8, 0.9]];
        let brush = |flow: Vec<f32>| {
            of(Kind::Airbrush {
                points: points.clone(),
                flow,
                radius: 0.1,
                feather: 0.5,
            })
        };
        let plain = of(Kind::Brush {
            points: points.clone(),
            radius: 0.1,
            feather: 0.5,
        });
        for i in 0..400 {
            let place = [(i % 20) as f32 / 19.0, (i / 20) as f32 / 19.0];
            expect_that!(at(&brush(vec![1.0; 3]), place), eq(at(&plain, place)));
        }
        let fading = brush(vec![1.0, 0.0, 0.5]);
        expect_that!(at(&fading, [0.2, 0.5]), near(1.0, 1e-5));
        expect_that!(at(&fading, [0.5, 0.5]), near(0.5, 1e-5));
        expect_that!(at(&fading, [0.8, 0.9]), near(0.5, 1e-5));
        let usable = |flow: Vec<f32>| brush(flow).is_usable();
        expect_that!(usable(vec![1.0; 3]), eq(true));
        expect_that!(usable(vec![1.0; 2]), eq(false));
        expect_that!(usable(vec![1.0, 1.1, 0.0]), eq(false));
    }

    #[gtest]
    fn a_polygon_is_full_inside_and_fades_inwards() {
        // An L of two arms, partly off the picture.
        let points = vec![
            [-0.5, 0.2],
            [0.4, 0.2],
            [0.4, 0.6],
            [0.9, 0.6],
            [0.9, 0.9],
            [-0.5, 0.9],
        ];
        let polygon = |feather| {
            of(Kind::Polygon {
                points: points.clone(),
                feather,
            })
        };
        let hard = polygon(0.0);
        for (place, inside) in [
            ([0.1, 0.4], 1.0),
            ([0.7, 0.4], 0.0),
            ([0.7, 0.75], 1.0),
            ([0.95, 0.75], 0.0),
            ([0.2, 0.1], 0.0),
            ([0.0, 0.5], 1.0),
            ([1.0, 1.0], 0.0),
        ] {
            expect_that!(at(&hard, place), eq(inside), "{place:?}");
        }
        // The frame is 300 by 200: a tenth of its longer side is 0.15 of its height.
        let soft = polygon(0.1);
        expect_that!(at(&soft, [0.1, 0.2 + 0.075]), near(0.5, 1e-3));
        expect_that!(at(&soft, [0.1, 0.4]), eq(1.0));
        expect_that!(at(&soft, [0.1, 0.19]), eq(0.0));
        expect_that!(at(&soft, [0.35, 0.5]), near(0.5, 1e-3));
        for few in [vec![], vec![[0.5, 0.5]], vec![[0.1, 0.1], [0.9, 0.9]]] {
            let mask = of(Kind::Polygon {
                points: few,
                feather: 0.1,
            });
            expect_that!(at(&mask, [0.5, 0.5]), eq(0.0));
            expect_that!(mask.is_usable(), eq(true));
        }
    }

    proptest! {
        /// Against every side looked at, without an index.
        #[test]
        fn a_polygon_is_what_its_sides_make_it(
            points in prop::collection::vec(prop::array::uniform2(-0.3f32..1.3), 3..12),
            place in prop::array::uniform2(0.0f32..1.0),
        ) {
            let sides = || points.iter().zip(points.iter().cycle().skip(1));
            let crossed = sides().filter(|(a, b)| {
                (a[1] > place[1]) != (b[1] > place[1])
                    && place[0] > a[0] + (place[1] - a[1]) / (b[1] - a[1]) * (b[0] - a[0])
            });
            let inside = crossed.count() % 2 == 1;
            let scaled = |p: &Place| [p[0], p[1] * 200.0 / 300.0];
            let far = sides().map(|(a, b)| away(scaled(&place), scaled(a), scaled(b)).0);
            let want = if inside { smooth(far.fold(f32::INFINITY, f32::min) / 0.2) } else { 0.0 };
            let got = at(&of(Kind::Polygon { points: points.clone(), feather: 0.2 }), place);
            prop_assert!((got - want).abs() < 1e-5, "{got} {want}");
        }
    }

    #[gtest]
    fn gradients_fade_between_their_ends() {
        let linear = Mask {
            shapes: vec![shape(
                Join::Add,
                Kind::Linear {
                    from: [0.0, 0.2],
                    to: [0.0, 0.6],
                },
            )],
            ..Mask::default()
        };
        expect_that!(at(&linear, [0.7, 0.1]), eq(1.0));
        expect_that!(at(&linear, [0.3, 0.4]), near(0.5, 1e-6));
        expect_that!(at(&linear, [0.3, 0.7]), eq(0.0));
        // Half as wide as the frame, and as high as it is.
        let radial = Mask {
            shapes: vec![shape(Join::Add, circle([0.5, 0.5], [0.25, 0.5], 0.5))],
            ..Mask::default()
        };
        expect_that!(at(&radial, [0.5, 0.5]), eq(1.0));
        expect_that!(at(&radial, [0.5 + 0.25 * 0.75, 0.5]), near(0.5, 1e-5));
        expect_that!(at(&radial, [0.5, 0.5 + 0.5 * 0.75]), near(0.5, 1e-5));
        expect_that!(at(&radial, [0.8, 0.5]), eq(0.0));
        // No shape is the whole picture.
        expect_that!(at(&Mask::default(), [0.9, 0.9]), eq(1.0));
    }

    #[gtest]
    fn shapes_join_in_turn() {
        let disc = |x| circle([x, 0.5], [0.2, 0.3], 0.0);
        let of = |join| Mask {
            shapes: vec![shape(Join::Add, disc(0.4)), shape(join, disc(0.6))],
            ..Mask::default()
        };
        let row = |join| [0.3, 0.5, 0.7].map(|x| at(&of(join), [x, 0.5]));
        expect_that!(row(Join::Add), eq([1.0, 1.0, 1.0]));
        expect_that!(row(Join::Subtract), eq([1.0, 0.0, 0.0]));
        expect_that!(row(Join::Intersect), eq([0.0, 1.0, 0.0]));
        let only = Mask {
            shapes: vec![shape(Join::Subtract, disc(0.6))],
            ..Mask::default()
        };
        expect_that!([0.3, 0.7].map(|x| at(&only, [x, 0.5])), eq([1.0, 0.0]));
    }

    #[gtest]
    fn ranges_narrow_a_mask() {
        let mask = Mask {
            luminance: Some(LuminanceRange {
                least: 0.5,
                most: 1.0,
                feather: 0.2,
            }),
            hue: Some(HueRange {
                hue: 350.0,
                width: 20.0,
                feather: 10.0,
            }),
            amount: 0.5,
            ..Mask::default()
        };
        let ready = Ready::new(&mask, 1.0, 1.0, &[]);
        expect_that!(ready.weight(1.0, 0.8, (5.0, 0.2)), near(0.5, 1e-6));
        expect_that!(ready.weight(1.0, 4.0, (5.0, 0.2)), near(0.5, 1e-6));
        expect_that!(ready.weight(1.0, 0.4, (5.0, 0.2)), near(0.25, 1e-6));
        expect_that!(ready.weight(1.0, 0.8, (15.0, 0.2)), near(0.25, 1e-6));
        expect_that!(ready.weight(1.0, 0.8, (30.0, 0.2)), eq(0.0));
        expect_that!(ready.weight(1.0, 0.8, (5.0, 0.0)), eq(0.0));
        let inverted = Mask {
            invert: true,
            ..mask.clone()
        };
        let ready = Ready::new(&inverted, 1.0, 1.0, &[]);
        expect_that!(ready.weight(1.0, 0.8, (30.0, 0.2)), near(0.5, 1e-6));
    }

    proptest! {
        /// The index leaves out no segment that reaches a place.
        #[test]
        fn a_stroke_is_as_near_as_its_nearest_segment(
            points in proptest::collection::vec(proptest::array::uniform2(-0.2f32..1.2), 1..12),
            here in proptest::array::uniform2(0f32..=1.0),
            radius in 0.01f32..0.3,
        ) {
            let kind = Kind::Brush { points: points.clone(), radius, feather: 0.5 };
            let mask = Mask { shapes: vec![shape(Join::Add, kind)], ..Mask::default() };
            let sides = [1.0, 200.0 / 300.0];
            // By walking every segment in small steps.
            let mut nearest = f32::INFINITY;
            for (i, a) in points.iter().enumerate() {
                let b = points.get(i + 1).unwrap_or(a);
                for t in 0..=2000 {
                    let t = t as f32 / 2000.0;
                    let away = |k: usize| (a[k] + (b[k] - a[k]) * t - here[k]) * sides[k];
                    nearest = nearest.min(away(0).hypot(away(1)));
                }
            }
            let want = fade(nearest / radius, 0.5);
            prop_assert!((at(&mask, here) - want).abs() < 0.02);
        }
    }

    /// Each number out of its range alone makes a mask of no use.
    #[gtest]
    fn every_number_of_a_mask_has_its_range() {
        let of = |kind: Kind| {
            let mask = Mask {
                shapes: vec![shape(Join::Add, kind)],
                ..Mask::default()
            };
            mask.is_usable()
        };
        let linear = |from, to| of(Kind::Linear { from, to });
        expect_true!(linear([-8.0, 0.0], [8.0, 1.0]));
        expect_false!(linear([-8.1, 0.0], [0.0, 1.0]));
        expect_false!(linear([0.0, 0.0], [0.0, f32::NAN]));
        let radial = |centre, radii, angle, feather| {
            of(Kind::Radial {
                centre,
                radii,
                angle,
                feather,
            })
        };
        expect_true!(radial([0.5; 2], [0.1, 8.0], -360.0, 1.0));
        expect_false!(radial([9.0, 0.5], [0.1; 2], 0.0, 0.0));
        expect_false!(radial([0.5; 2], [0.1, 0.0], 0.0, 0.0));
        expect_false!(radial([0.5; 2], [0.1; 2], 361.0, 0.0));
        expect_false!(radial([0.5; 2], [0.1; 2], 0.0, 1.1));
        let brush = |n: usize, at, radius, feather| {
            of(Kind::Brush {
                points: vec![at; n],
                radius,
                feather,
            })
        };
        expect_true!(brush(MAX_POINTS, [0.5; 2], 1.0, 0.0));
        expect_false!(brush(MAX_POINTS + 1, [0.5; 2], 1.0, 0.0));
        expect_false!(brush(1, [0.5, 9.0], 1.0, 0.0));
        expect_false!(brush(1, [0.5; 2], 1.1, 0.0));
        expect_false!(brush(1, [0.5; 2], 1.0, -0.1));
        let bright = |least, most, feather| {
            let luminance = Some(LuminanceRange {
                least,
                most,
                feather,
            });
            Mask {
                luminance,
                ..Mask::default()
            }
            .is_usable()
        };
        expect_true!(bright(0.0, 1.0, 1.0) && bright(0.5, 0.5, 0.0));
        expect_false!(bright(-0.1, 1.0, 0.0));
        expect_false!(bright(0.0, 1.1, 0.0));
        expect_false!(bright(0.6, 0.5, 0.0));
        expect_false!(bright(0.0, 1.0, 1.1));
        let hue = |hue, width, feather| {
            let hue = Some(HueRange {
                hue,
                width,
                feather,
            });
            Mask {
                hue,
                ..Mask::default()
            }
            .is_usable()
        };
        expect_true!(hue(-360.0, 360.0, 0.0));
        expect_false!(hue(361.0, 0.0, 0.0));
        expect_false!(hue(0.0, -1.0, 0.0));
        expect_false!(hue(0.0, 0.0, 361.0));
        let many = |n: usize, amount| {
            let one = shape(Join::Add, circle([0.5; 2], [0.1; 2], 0.0));
            Mask {
                shapes: vec![one; n],
                amount,
                ..Mask::default()
            }
            .is_usable()
        };
        expect_true!(many(MAX_SHAPES, 1.0));
        expect_false!(many(MAX_SHAPES + 1, 1.0));
        expect_false!(many(0, 1.1));
    }
}
