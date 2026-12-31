//! Lookup tables: a look that another program made, as Adobe's `.cube` files have it, laid over the
//! finished colours.

use super::Fingerprint;
use crate::develop::color::{self, Matrix, held, srgb_decode, srgb_encode};
use crate::{ColorSpace, Error, Result};
use serde::{Deserialize, Serialize};

/// The most entries along a side of a three-way table, and of a one-way one: the format's own.
const MOST: [usize; 2] = [256, 65536];

/// The colours a [`Lut`] takes and gives. A file does not say; whoever made it does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum LutSpace {
    /// sRGB, with its transfer curve.
    #[default]
    Srgb,
    /// sRGB's colours with the display curve of BT.1886, a power of 2.4: what looks for video are for.
    Rec709,
    /// Display P3.
    DisplayP3,
    /// Adobe RGB (1998).
    AdobeRgb,
    /// sRGB without its transfer curve.
    LinearSrgb,
}

impl LutSpace {
    fn space(self) -> ColorSpace {
        match self {
            Self::Srgb | Self::Rec709 | Self::LinearSrgb => ColorSpace::Srgb,
            Self::DisplayP3 => ColorSpace::DisplayP3,
            Self::AdobeRgb => ColorSpace::AdobeRgb,
        }
    }

    /// Light as this counts it, below 0 the same way about 0.
    fn encode(self, v: f32) -> f32 {
        let own = match self {
            Self::Srgb | Self::DisplayP3 => srgb_encode(v.abs()),
            Self::Rec709 => v.abs().powf(1.0 / 2.4),
            Self::AdobeRgb => v.abs().powf(256.0 / 563.0),
            Self::LinearSrgb => v.abs(),
        };
        own.copysign(v)
    }

    fn decode(self, v: f32) -> f32 {
        let own = match self {
            Self::Srgb | Self::DisplayP3 => srgb_decode(v.abs()),
            Self::Rec709 => v.abs().powf(2.4),
            Self::AdobeRgb => v.abs().powf(563.0 / 256.0),
            Self::LinearSrgb => v.abs(),
        };
        own.copysign(v)
    }
}

/// Entries at even steps from `least` to `most` of each colour.
#[derive(Clone, Debug, PartialEq)]
struct Table {
    size: usize,
    least: [f32; 3],
    most: [f32; 3],
    entries: Vec<[f32; 3]>,
}

impl Table {
    /// Where `v` of channel `c` is among the entries: the one before it, and how far past that.
    fn place(&self, c: usize, v: f32) -> (usize, f32) {
        let last = (self.size - 1) as f32;
        let part = (v - self.least[c]) / (self.most[c] - self.least[c]);
        let at = held(part * last, 0.0, last);
        let i = (at as usize).min(self.size - 2);
        (i, at - i as f32)
    }

    fn held(&self, v: [f32; 3]) -> [f32; 3] {
        std::array::from_fn(|c| held(v[c], self.least[c], self.most[c]))
    }

    /// Each channel by its own column.
    fn one_way(&self, v: [f32; 3]) -> [f32; 3] {
        std::array::from_fn(|c| {
            let (i, part) = self.place(c, v[c]);
            let (a, b) = (self.entries[i][c], self.entries[i + 1][c]);
            a + (b - a) * part
        })
    }

    /// Between the four corners of the one of a cube's six tetrahedra that `v` is in. Greys come of
    /// greys alone, which eight corners would not give.
    fn three_way(&self, v: [f32; 3]) -> [f32; 3] {
        let places: [(usize, f32); 3] = std::array::from_fn(|c| self.place(c, v[c]));
        let steps = [1, self.size, self.size * self.size];
        let mut at: usize = (0..3).map(|c| places[c].0 * steps[c]).sum();
        let mut order = [0, 1, 2];
        order.sort_by(|&a, &b| places[b].1.total_cmp(&places[a].1));
        let mut out = self.entries[at];
        // From the near corner to the far one, along the channel that is furthest first.
        for c in order {
            let next = at + steps[c];
            for (k, out) in out.iter_mut().enumerate() {
                *out += places[c].1 * (self.entries[next][k] - self.entries[at][k]);
            }
            at = next;
        }
        out
    }
}

/// A lookup table: one of each channel, one of all three together, or the first and then the second.
#[derive(Clone, Debug, PartialEq)]
pub struct Lut {
    name: String,
    one: Option<Table>,
    three: Option<Table>,
}

impl Lut {
    /// Reads a `.cube` file, to be known by `name`, or by the title in it if `name` is empty.
    ///
    /// Both Adobe's form (`DOMAIN_MIN`, `DOMAIN_MAX`) and Resolve's (`LUT_1D_INPUT_RANGE`,
    /// `LUT_3D_INPUT_RANGE`, and a one-way table before a three-way one) are read.
    pub fn from_cube(name: &str, text: &str) -> Result<Self> {
        let wrong = |line: &str| {
            let start: String = line.chars().take(60).collect();
            Error::Damaged(format!(
                "lookup table has a line that does not read: {start:?}"
            ))
        };
        let mut title = String::new();
        let mut sizes = [0usize; 2];
        let mut ranges = [[[0.0f32; 3], [1.0; 3]]; 2];
        let mut entries: Vec<[f32; 3]> = Vec::new();
        for line in text.trim_start_matches('\u{feff}').lines() {
            let line = line.trim();
            let (word, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
            let numbers = |text: &str| -> Option<Vec<f32>> {
                let numbers = text.split_whitespace().map(|v| v.parse::<f32>().ok());
                numbers.map(|v| v.filter(|v| v.is_finite())).collect()
            };
            let three = |text: &str| <[f32; 3]>::try_from(numbers(text)?).ok();
            match word {
                "" => {}
                _ if line.starts_with('#') => {}
                "TITLE" => title = rest.trim().trim_matches('"').to_owned(),
                "LUT_1D_SIZE" | "LUT_3D_SIZE" => {
                    let k = usize::from(word == "LUT_3D_SIZE");
                    let size = rest.trim().parse().ok();
                    let size = size.filter(|n| (2..=MOST[1 - k]).contains(n));
                    if sizes[k] != 0 || !entries.is_empty() {
                        return Err(wrong(line));
                    }
                    sizes[k] = size.ok_or_else(|| wrong(line))?;
                }
                "DOMAIN_MIN" | "DOMAIN_MAX" => {
                    let k = usize::from(word == "DOMAIN_MAX");
                    let end = three(rest).ok_or_else(|| wrong(line))?;
                    ranges.iter_mut().for_each(|range| range[k] = end);
                }
                "LUT_1D_INPUT_RANGE" | "LUT_3D_INPUT_RANGE" => {
                    let k = usize::from(word == "LUT_3D_INPUT_RANGE");
                    let ends = numbers(rest).ok_or_else(|| wrong(line))?;
                    let [least, most] = ends[..] else {
                        return Err(wrong(line));
                    };
                    ranges[k] = [[least; 3], [most; 3]];
                }
                _ => {
                    entries.push(three(line).ok_or_else(|| wrong(line))?);
                    if sizes == [0; 2] {
                        return Err(wrong(line));
                    }
                }
            }
        }
        let [one, three] = sizes;
        if entries.len() != one + three.pow(3) || entries.is_empty() {
            return Err(Error::Damaged(format!(
                "lookup table has {} entries, not the {} of its size",
                entries.len(),
                one + three.pow(3)
            )));
        }
        let rest = entries.split_off(one);
        let table = |k: usize, entries: Vec<[f32; 3]>| {
            let [least, most] = ranges[k];
            let usable = (0..3).all(|c| most[c] - least[c] > 1e-6);
            match usable || entries.is_empty() {
                true => Ok((!entries.is_empty()).then_some(Table {
                    size: sizes[k],
                    least,
                    most,
                    entries,
                })),
                false => Err(Error::Damaged("lookup table is for an empty range".into())),
            }
        };
        Ok(Self {
            name: if name.is_empty() { title } else { name.into() },
            one: table(0, entries)?,
            three: table(1, rest)?,
        })
    }

    /// What an edit calls it by: [`LutParams::name`].
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The least and the most of red, green and blue that it is made for. What is outside is moved
    /// as the nearest inside is.
    pub fn domain(&self) -> [[f32; 3]; 2] {
        let first = self.one.as_ref().or(self.three.as_ref());
        first.map_or([[0.0; 3], [1.0; 3]], |t| [t.least, t.most])
    }

    pub(super) fn fingerprint(&self) -> String {
        let mut hash = Fingerprint::default();
        for table in [&self.one, &self.three] {
            let Some(t) = table else {
                hash.bytes(&[]);
                continue;
            };
            hash.text(&t.size.to_string());
            hash.floats(&t.least);
            hash.floats(&t.most);
            hash.floats(t.entries.as_flattened());
        }
        hash.done()
    }

    /// `v` looked up; past the table's ends it is as far off as it was, so that a table which changes
    /// nothing does so for every colour.
    fn at(&self, mut v: [f32; 3]) -> [f32; 3] {
        let tables = [&self.one, &self.three].into_iter().enumerate();
        for (k, table) in tables.filter_map(|(k, t)| Some((k, t.as_ref()?))) {
            let inside = table.held(v);
            let to = match k {
                0 => table.one_way(inside),
                _ => table.three_way(inside),
            };
            v = std::array::from_fn(|c| to[c] + (v[c] - inside[c]));
        }
        v
    }
}

/// The [`Lut`] an edit is made with, which must then be given to the [`Editor`](super::Editor): it is
/// not saved with the edit.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[non_exhaustive]
pub struct LutParams {
    /// [`Lut::name`].
    pub name: String,
    /// The colours it is for.
    pub space: LutSpace,
    /// How much of it: 0 to 1.
    pub amount: f32,
}

impl Default for LutParams {
    fn default() -> Self {
        Self {
            name: String::new(),
            space: LutSpace::default(),
            amount: 1.0,
        }
    }
}

/// A [`Lut`] made ready, on linear ProPhoto.
#[derive(Clone, Debug)]
pub(super) struct Ready<'a> {
    lut: &'a Lut,
    space: LutSpace,
    amount: f32,
    to: Matrix,
    back: Matrix,
}

impl<'a> Ready<'a> {
    pub fn new(lut: &'a Lut, params: &LutParams) -> Self {
        let from_prophoto = color::inverse(&color::prophoto_from_srgb()).unwrap_or(color::IDENTITY);
        let to = color::mul(&params.space.space().srgb_to(), &from_prophoto);
        Self {
            lut,
            space: params.space,
            amount: params.amount,
            to,
            back: color::inverse(&to).unwrap_or(color::IDENTITY),
        }
    }

    pub fn apply(&self, c: [f32; 3]) -> [f32; 3] {
        let own = color::apply(&self.to, c).map(|v| self.space.encode(v));
        let own = own.map(|v| if v.is_nan() { 0.0 } else { v });
        let to = self.lut.at(own);
        let mixed: [f32; 3] =
            std::array::from_fn(|c| self.space.decode(own[c] + (to[c] - own[c]) * self.amount));
        color::apply(&self.back, mixed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use googletest::prelude::*;
    use proptest::prelude::*;
    use rstest::rstest;

    /// A three-way table of `size` that gives `f` of each place, from `least` to `most`.
    fn cube(size: usize, [least, most]: [f32; 2], f: impl Fn([f32; 3]) -> [f32; 3]) -> String {
        let mut out = format!(
            "# made up\nTITLE \"A look\"\nLUT_3D_SIZE {size}\nDOMAIN_MIN {least} {least} {least}\nDOMAIN_MAX {most} {most} {most}\n\n"
        );
        let at = |i: usize| least + (most - least) * i as f32 / (size - 1) as f32;
        for i in 0..size.pow(3) {
            // Red changes first.
            let [r, g, b] = f([at(i % size), at(i / size % size), at(i / size / size)]);
            out += &format!("{r} {g} {b}\n");
        }
        out
    }

    fn ready(lut: &Lut, space: LutSpace, amount: f32) -> Ready<'_> {
        Ready::new(
            lut,
            &LutParams {
                space,
                amount,
                ..LutParams::default()
            },
        )
    }

    #[gtest]
    fn a_table_that_changes_nothing_does_so_for_every_colour() {
        let one = "LUT_1D_SIZE 3\n0 0 0\n.5 .5 .5\n1 1 1\n";
        let both = format!("LUT_1D_SIZE 2\nLUT_3D_SIZE 2\n0 0 0\n1 1 1\n{}", {
            let all = cube(2, [0.0, 1.0], |v| v);
            all.split_once("\n\n").unwrap().1.to_owned()
        });
        for text in [
            cube(5, [0.0, 1.0], |v| v),
            one.into(),
            both,
            cube(3, [-0.5, 2.0], |v| v),
        ] {
            let lut = Lut::from_cube("x", &text).unwrap();
            for space in [
                LutSpace::Srgb,
                LutSpace::Rec709,
                LutSpace::DisplayP3,
                LutSpace::AdobeRgb,
                LutSpace::LinearSrgb,
            ] {
                let ready = ready(&lut, space, 1.0);
                // In the table, wider than it, brighter than white, and black.
                for c in [[0.2, 0.4, 0.1], [0.0, 0.9, 0.0], [4.0, 2.0, 1.0], [0.0; 3]] {
                    let got = ready.apply(c);
                    for k in 0..3 {
                        expect_that!(
                            got[k],
                            near(c[k], 2e-4 * c[k].abs().max(1.0)),
                            "{space:?} {c:?}"
                        );
                    }
                }
            }
        }
    }

    #[gtest]
    fn a_table_is_read_red_first_and_between_its_entries() {
        let swap = Lut::from_cube("", &cube(4, [0.0, 1.0], |[r, g, b]| [b, r * 0.5, g])).unwrap();
        expect_that!(swap.name(), eq("A look"));
        for v in [
            [0.1, 0.5, 0.9],
            [0.9, 0.5, 0.1],
            [0.5, 0.9, 0.1],
            [0.3, 0.3, 0.3],
        ] {
            let [r, g, b] = v;
            for (got, want) in swap.at(v).into_iter().zip([b, r * 0.5, g]) {
                expect_that!(got, near(want, 1e-6), "{v:?}");
            }
        }
        // Each channel's own column.
        let one = Lut::from_cube("x", "LUT_1D_SIZE 2\nDOMAIN_MAX 2 1 1\n0 1 0\n1 0 .5").unwrap();
        expect_that!(one.at([1.0, 0.25, 0.5]), eq([0.5, 0.75, 0.25]));
        expect_that!(one.domain(), eq([[0.0; 3], [2.0, 1.0, 1.0]]));
        // Resolve's form.
        let text = "LUT_1D_SIZE 2\nLUT_1D_INPUT_RANGE -1 1\n0 0 0\n1 1 1";
        expect_that!(
            Lut::from_cube("x", text).unwrap().at([0.0; 3]),
            eq([0.5; 3])
        );
    }

    #[gtest]
    fn half_of_a_table_is_half_way_to_it() {
        let lut = Lut::from_cube("x", &cube(2, [0.0, 1.0], |_| [1.0; 3])).unwrap();
        let grey = |amount| ready(&lut, LutSpace::Srgb, amount).apply([0.0; 3]);
        expect_that!(grey(0.0), each(near(0.0, 1e-6)));
        expect_that!(grey(0.5), each(near(srgb_decode(0.5), 1e-4)));
        expect_that!(grey(1.0), each(near(1.0, 1e-4)));
        expect_that!(
            ready(&lut, LutSpace::Srgb, 1.0).apply([f32::NAN; 3])[0].is_finite(),
            eq(true)
        );
    }

    #[rstest]
    #[case::empty("")]
    #[case::no_size("0 0 0\n1 1 1")]
    #[case::short("LUT_3D_SIZE 2\n0 0 0")]
    #[case::long("LUT_1D_SIZE 2\n0 0 0\n1 1 1\n1 1 1")]
    #[case::one("LUT_1D_SIZE 1\n0 0 0")]
    #[case::huge("LUT_3D_SIZE 257\n0 0 0")]
    #[case::overflow("LUT_1D_SIZE 99999999999999999999\n0 0 0")]
    #[case::twice("LUT_1D_SIZE 2\nLUT_1D_SIZE 2\n0 0 0\n1 1 1")]
    #[case::text("LUT_1D_SIZE 2\n0 0 0\n1 1 one")]
    #[case::infinite("LUT_1D_SIZE 2\n0 0 0\n1 1 inf")]
    #[case::four("LUT_1D_SIZE 2\n0 0 0 0\n1 1 1 1")]
    #[case::range("LUT_1D_SIZE 2\nDOMAIN_MAX 0 1 1\n0 0 0\n1 1 1")]
    #[case::unknown("LUT_1D_SIZE 2\nGAMMA 2\n0 0 0\n1 1 1")]
    fn what_is_no_table_is_refused(#[case] text: &str) {
        assert_that!(Lut::from_cube("x", text), err(anything()));
    }

    proptest! {
        #[test]
        fn any_text_is_read_or_refused(text in "(LUT_[13]D_SIZE [0-9]{1,2}\n)?([0-9. -]{0,12}\n){0,9}") {
            if let Ok(lut) = Lut::from_cube("x", &text) {
                prop_assert!(lut.at([0.3, 9.0, -1.0]).iter().all(|v| v.is_finite()));
            }
        }
    }
}
