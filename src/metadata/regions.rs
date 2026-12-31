//! Parts of a picture that something is said of: faces and their names, pets, focus points and
//! codes. As the Metadata Working Group has them (`mwg-rs:Regions`), which Lightroom, digiKam and
//! Apple's Photos write, and as Microsoft does (`MP:RegionInfo`).

use super::xmp::{ArrayKind, Property, Xmp, XmpValue, ns};

/// The Metadata Working Group's structures, and those of XMP that they are made of.
const RS: &str = "http://www.metadataworkinggroup.com/schemas/regions/";
const AREA: &str = "http://ns.adobe.com/xmp/sType/Area#";
const DIMENSIONS: &str = "http://ns.adobe.com/xap/1.0/sType/Dimensions#";
/// Microsoft's three, each inside the one before.
const MP: &str = "http://ns.microsoft.com/photo/1.2/";
const MPRI: &str = "http://ns.microsoft.com/photo/1.2/t/RegionInfo#";
const MPREG: &str = "http://ns.microsoft.com/photo/1.2/t/Region#";

/// How far apart two pictures' proportions may be and still have the same regions: a RAW file's
/// preview is a few pixels off its samples.
const SAME_SHAPE: f64 = 0.02;

/// What is in a [`Region`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum RegionKind {
    /// A person's face.
    Face,
    /// An animal.
    Pet,
    /// Where the camera focused.
    Focus,
    /// A code, of lines or of squares.
    BarCode,
}

impl RegionKind {
    const ALL: [(Self, &str); 4] = [
        (Self::Face, "Face"),
        (Self::Pet, "Pet"),
        (Self::Focus, "Focus"),
        (Self::BarCode, "BarCode"),
    ];

    fn named(self) -> &'static str {
        let found = Self::ALL.iter().find(|(kind, _)| *kind == self);
        found.map_or("", |(_, name)| name)
    }
}

/// A part of a picture and what is said of it. Its place is of the picture as it is stored, before
/// any EXIF orientation turns it: 0 is the left or top edge and 1 the right or bottom one, as in a
/// [`FocusArea`](super::FocusArea).
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct Region {
    /// Its middle, across.
    pub x: f64,
    /// Its middle, down.
    pub y: f64,
    /// Its width; 0 for a point.
    pub width: f64,
    /// Its height; 0 for a point.
    pub height: f64,
    /// What it is of; `None` where that is not said or is none of these.
    pub kind: Option<RegionKind>,
    /// Who or what is in it.
    pub name: Option<String>,
    /// More about that.
    pub description: Option<String>,
    /// What else the file says of it, kept as it is.
    more: Vec<Property>,
}

impl Region {
    /// The rectangle about the middle (`x`, `y`).
    pub fn new(x: f64, y: f64, width: f64, height: f64) -> Self {
        Self {
            x,
            y,
            width,
            height,
            ..Self::default()
        }
    }

    /// A face, of `name` if that is known.
    pub fn face(x: f64, y: f64, width: f64, height: f64, name: Option<&str>) -> Self {
        Self {
            kind: Some(RegionKind::Face),
            name: name.map(str::to_owned),
            ..Self::new(x, y, width, height)
        }
    }

    /// Whether its middle is in the picture and its size one it can have.
    fn is_sound(&self) -> bool {
        let within = |v: f64| (0.0..=1.0).contains(&v);
        let size = |v: f64| v.is_finite() && v >= 0.0;
        within(self.x) && within(self.y) && size(self.width) && size(self.height)
    }

    /// Where it is once `to` has moved each place of the picture; `None` where its middle is out
    /// of the picture then. What of it is outside is cut off.
    fn moved(&self, to: impl Fn([f64; 2]) -> [f64; 2]) -> Option<Self> {
        let middle = to([self.x, self.y]);
        if !middle.iter().all(|v| (0.0..=1.0).contains(v)) {
            return None;
        }
        let mut ends = [[f64::INFINITY, f64::NEG_INFINITY]; 2];
        for (across, down) in [(-0.5, -0.5), (0.5, -0.5), (-0.5, 0.5), (0.5, 0.5)] {
            let corner = to([self.x + across * self.width, self.y + down * self.height]);
            for (end, v) in ends.iter_mut().zip(corner) {
                *end = [end[0].min(v), end[1].max(v)];
            }
        }
        let [[left, right], [top, bottom]] = ends.map(|end| end.map(|v| v.clamp(0.0, 1.0)));
        Some(Self {
            x: (left + right) / 2.0,
            y: (top + bottom) / 2.0,
            width: right - left,
            height: bottom - top,
            ..self.clone()
        })
    }

    /// One as the Metadata Working Group has it, of a picture of `size`.
    fn read(p: &Property, size: Option<(u32, u32)>) -> Option<Self> {
        let area = p.field(RS, "Area")?;
        let number = |name| {
            area.field(AREA, name)?
                .as_text()?
                .trim()
                .parse::<f64>()
                .ok()
        };
        let sides = size.map(|(w, h)| [f64::from(w), f64::from(h)]);
        let unit = area.field(AREA, "unit").and_then(Property::as_text);
        // Against the standard, but some do.
        let per = match unit {
            Some("pixel") => sides?,
            _ => [1.0; 2],
        };
        let mut out = Self::new(number("x")? / per[0], number("y")? / per[1], 0.0, 0.0);
        if let Some(d) = number("d") {
            // A circle's is of the shorter side.
            let [w, h] = sides.unwrap_or([1.0; 2]);
            let d = if unit == Some("pixel") {
                d
            } else {
                d * w.min(h)
            };
            (out.width, out.height) = (d / w, d / h);
        } else {
            out.width = number("w").unwrap_or(0.0) / per[0];
            out.height = number("h").unwrap_or(0.0) / per[1];
        }
        let text = |name| {
            let text = p.field(RS, name)?.as_text()?.trim();
            (!text.is_empty()).then(|| text.to_owned())
        };
        // The standard's own examples have a title for a name.
        out.name = text("Name").or_else(|| text("Title"));
        out.description = text("Description");
        let kind = text("Type");
        let known = RegionKind::ALL.iter();
        out.kind = kind.and_then(|k| known.clone().find(|(_, n)| *n == k).map(|(kind, _)| *kind));
        if let XmpValue::Struct(fields) = &p.value {
            let own = |f: &&Property| {
                let read = match f.name.as_str() {
                    "Area" | "Name" | "Description" => true,
                    "Title" => out.name.is_some(),
                    "Type" => out.kind.is_some(),
                    _ => false,
                };
                !(f.space == RS && read)
            };
            out.more = fields.iter().filter(own).cloned().collect();
        }
        out.is_sound().then_some(out)
    }

    fn write(&self) -> Property {
        let number = |name, v: f64| Property::text(AREA, name, &plain(v));
        let mut area = vec![number("x", self.x), number("y", self.y)];
        if self.width > 0.0 || self.height > 0.0 {
            area.extend([number("w", self.width), number("h", self.height)]);
        }
        area.push(Property::text(AREA, "unit", "normalized"));
        let mut fields = vec![Property::new(RS, "Area", XmpValue::Struct(area))];
        let kind = self.kind.map(RegionKind::named);
        for (name, text) in [
            ("Type", kind),
            ("Name", self.name.as_deref()),
            ("Description", self.description.as_deref()),
        ] {
            fields.extend(text.map(|t| Property::text(RS, name, t)));
        }
        // What was kept may since have been said here.
        let said: Vec<String> = fields.iter().map(|f| f.name.clone()).collect();
        let more = self.more.iter();
        fields.extend(
            more.filter(|f| f.space != RS || !said.contains(&f.name))
                .cloned(),
        );
        Property::new(ns::RDF, "li", XmpValue::Struct(fields))
    }

    /// One as Microsoft has it: the left, the top, the width and the height.
    fn read_microsoft(p: &Property) -> Option<Self> {
        let text = p.field(MPREG, "Rectangle")?.as_text()?;
        let parts: Vec<f64> = text
            .split(',')
            .map_while(|v| v.trim().parse().ok())
            .collect();
        let &[left, top, width, height] = parts.as_slice() else {
            return None;
        };
        let name = p.field(MPREG, "PersonDisplayName");
        let name = name.and_then(Property::as_text).map(str::trim);
        let name = name.filter(|n| !n.is_empty());
        let out = Self::face(left + width / 2.0, top + height / 2.0, width, height, name);
        out.is_sound().then_some(out)
    }

    fn write_microsoft(&self) -> Property {
        let [left, top] = [self.x - self.width / 2.0, self.y - self.height / 2.0];
        let place = [left, top, self.width, self.height].map(plain).join(", ");
        let mut fields = vec![Property::text(MPREG, "Rectangle", &place)];
        let name = self.name.iter();
        fields.extend(name.map(|n| Property::text(MPREG, "PersonDisplayName", n)));
        Property::new(ns::RDF, "li", XmpValue::Struct(fields))
    }
}

/// `v` to a millionth, which is less than a pixel of any picture.
fn plain(v: f64) -> String {
    let text = format!("{v:.6}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    match text {
        "-0" => "0".to_owned(),
        _ => text.to_owned(),
    }
}

/// The regions of a picture.
///
/// ```
/// use fcs_raw::metadata::{Region, Regions, Xmp};
///
/// let mut regions = Regions::new(6000, 4000);
/// regions.list.push(Region::face(0.4, 0.3, 0.1, 0.2, Some("Ada")));
/// let mut xmp = Xmp::default();
/// regions.write_to(&mut xmp);
/// assert_eq!(Regions::from_xmp(&xmp), regions);
/// ```
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct Regions {
    /// The width and height of the picture they were placed on, as it is stored; `None` where the
    /// file does not say.
    pub size: Option<(u32, u32)>,
    /// Each of them.
    pub list: Vec<Region>,
}

impl Regions {
    /// None yet, of a picture stored `width` by `height`.
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            size: Some((width, height)),
            list: Vec::new(),
        }
    }

    /// What a packet says: the Metadata Working Group's regions, or else Microsoft's. One whose
    /// middle is out of the picture is passed over, as the standard asks.
    pub fn from_xmp(xmp: &Xmp) -> Self {
        if let Some(own) = xmp.get(RS, "Regions") {
            let size = own.field(RS, "AppliedToDimensions").and_then(|size| {
                let side = |name| {
                    let text = size.field(DIMENSIONS, name)?.as_text()?;
                    let side = text.trim().parse::<f64>().ok()?;
                    Some(side as u32).filter(|&n| n > 0)
                };
                Some((side("w")?, side("h")?))
            });
            let all = own.field(RS, "RegionList").map(Property::items);
            let all = all.unwrap_or_default().iter();
            return Self {
                size,
                list: all.filter_map(|p| Region::read(p, size)).collect(),
            };
        }
        let all = xmp
            .get(MP, "RegionInfo")
            .and_then(|r| r.field(MPRI, "Regions"));
        let all = all.map(Property::items).unwrap_or_default().iter();
        Self {
            size: None,
            list: all.filter_map(Region::read_microsoft).collect(),
        }
    }

    /// Makes `xmp` say these, in place of any it has: as the Metadata Working Group does, and as
    /// Microsoft does too where it had such. None at all takes both out. One whose middle is out
    /// of the picture, or whose place is no number, is left out.
    pub fn write_to(&self, xmp: &mut Xmp) {
        let microsoft = xmp.remove(MP, "RegionInfo");
        let sound = || self.list.iter().filter(|r| r.is_sound());
        if sound().next().is_none() {
            xmp.remove(RS, "Regions");
            return;
        }
        let mut fields = Vec::new();
        if let Some((w, h)) = self.size {
            let side = |name, v: u32| Property::text(DIMENSIONS, name, &v.to_string());
            let unit = Property::text(DIMENSIONS, "unit", "pixel");
            let size = XmpValue::Struct(vec![side("w", w), side("h", h), unit]);
            fields.push(Property::new(RS, "AppliedToDimensions", size));
        }
        let list = XmpValue::Array(ArrayKind::Bag, sound().map(Region::write).collect());
        fields.push(Property::new(RS, "RegionList", list));
        xmp.set(Property::new(RS, "Regions", XmpValue::Struct(fields)));
        // Its are people's only.
        let people = sound().filter(|r| r.kind.is_none_or(|k| k == RegionKind::Face));
        let people: Vec<_> = people.map(Region::write_microsoft).collect();
        if microsoft && !people.is_empty() {
            let list = Property::new(MPRI, "Regions", XmpValue::Array(ArrayKind::Bag, people));
            let info = XmpValue::Struct(vec![list]);
            xmp.set(Property::new(MP, "RegionInfo", info));
        }
    }

    /// Whether they can be of a picture stored `width` by `height`: one of other proportions has
    /// been cropped or turned since by a program that left them as they were. Those that do not
    /// say what they were placed on can.
    pub fn fit(&self, width: u32, height: u32) -> bool {
        self.size.is_none_or(|(w, h)| {
            let [now, then] = [(width, height), (w, h)].map(|(w, h)| f64::from(w) / f64::from(h));
            (now / then - 1.0).abs() <= SAME_SHAPE
        })
    }

    /// These once `to` has moved each place, on a picture of `size`.
    pub(crate) fn moved(&self, size: (u32, u32), to: impl Fn([f64; 2]) -> [f64; 2]) -> Self {
        Self {
            size: Some(size),
            list: self.list.iter().filter_map(|r| r.moved(&to)).collect(),
        }
    }

    /// These on the picture turned upright by an EXIF `orientation`, to draw them on it or to save
    /// it so.
    pub fn upright(&self, orientation: u16) -> Self {
        let turned = |[x, y]: [f64; 2]| match orientation {
            2 => [1.0 - x, y],
            3 => [1.0 - x, 1.0 - y],
            4 => [x, 1.0 - y],
            5 => [y, x],
            6 => [1.0 - y, x],
            7 => [1.0 - y, 1.0 - x],
            8 => [y, 1.0 - x],
            _ => [x, y],
        };
        self.turned(orientation, turned)
    }

    /// These, placed on an upright picture, on the picture as it is stored: the way back from
    /// [`Regions::upright`].
    pub fn stored(&self, orientation: u16) -> Self {
        // Only the two quarter turns are not their own way back.
        self.upright(match orientation {
            6 => 8,
            8 => 6,
            own => own,
        })
    }

    fn turned(&self, orientation: u16, to: impl Fn([f64; 2]) -> [f64; 2]) -> Self {
        let size = self.size.map(|(w, h)| match orientation {
            5..=8 => (h, w),
            _ => (w, h),
        });
        Self {
            size,
            ..self.moved((0, 0), to)
        }
    }

    /// Those whose middles are in the part of the picture from (`x`, `y`), `width` by `height`, all
    /// in fractions of it, and where they are in that part. A face that reaches out of it is cut.
    pub fn cropped(&self, [x, y, width, height]: [f64; 4]) -> Self {
        let size = self.size.map(|(w, h)| {
            let side = |all: u32, part: f64| ((f64::from(all) * part).round() as u32).max(1);
            (side(w, width), side(h, height))
        });
        Self {
            size,
            ..self.moved((0, 0), |[u, v]| [(u - x) / width, (v - y) / height])
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use googletest::prelude::*;
    use rstest::rstest;

    fn near(a: &Region, b: [f64; 4]) -> bool {
        let a = [a.x, a.y, a.width, a.height];
        a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-6)
    }

    fn one(region: Region) -> Regions {
        Regions {
            list: vec![region],
            ..Regions::new(600, 400)
        }
    }

    /// A point has no sides, and Microsoft's own are only written beside what was there of them.
    #[gtest]
    fn no_more_is_written_than_there_is() {
        let mut xmp = Xmp::default();
        let mut all = one(Region::new(0.5, 0.5, 0.0, 0.0));
        all.list.push(Region::face(0.2, 0.2, 0.1, 0.1, Some("Ada")));
        all.write_to(&mut xmp);
        expect_that!(xmp.get(MP, "RegionInfo"), none());
        let list = xmp.get(RS, "Regions").unwrap();
        let list = list.field(RS, "RegionList").unwrap().items();
        let side = |i: usize| list[i].field(RS, "Area").unwrap().field(AREA, "w");
        expect_that!(side(0), none());
        expect_that!(side(1), some(anything()));
    }

    const BOTH: &str = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
     <rdf:Description rdf:about="" xmlns:mwg-rs="http://www.metadataworkinggroup.com/schemas/regions/"
      xmlns:stDim="http://ns.adobe.com/xap/1.0/sType/Dimensions#" xmlns:stArea="http://ns.adobe.com/xmp/sType/Area#">
      <mwg-rs:Regions rdf:parseType="Resource">
       <mwg-rs:AppliedToDimensions stDim:w="4288" stDim:h="2848" stDim:unit="pixel"/>
       <mwg-rs:RegionList><rdf:Bag>
        <rdf:li rdf:parseType="Resource"><mwg-rs:Area stArea:x="0.5" stArea:y="0.25" stArea:w="0.06" stArea:h="0.09" stArea:unit="normalized"/>
         <mwg-rs:Type>Face</mwg-rs:Type><mwg-rs:Name>Ada</mwg-rs:Name></rdf:li>
        <rdf:li rdf:parseType="Resource"><mwg-rs:Area stArea:x="0.5" stArea:y="0.5" stArea:d="0.1" stArea:unit="normalized"/>
         <mwg-rs:Type>Focus</mwg-rs:Type><mwg-rs:FocusUsage>EvaluatedUsed</mwg-rs:FocusUsage></rdf:li>
        <rdf:li><rdf:Description mwg-rs:Type="Tree" mwg-rs:Title="Oak"><mwg-rs:Area stArea:x="1072" stArea:y="712" stArea:w="428.8" stArea:h="569.6" stArea:unit="pixel"/></rdf:Description></rdf:li>
        <rdf:li rdf:parseType="Resource"><mwg-rs:Area stArea:x="1.5" stArea:y="0.5" stArea:w="0.1" stArea:h="0.1"/></rdf:li>
       </rdf:Bag></mwg-rs:RegionList>
      </mwg-rs:Regions>
     </rdf:Description></rdf:RDF></x:xmpmeta>"#;

    #[gtest]
    fn the_standards_regions_are_read() {
        let regions = Regions::from_xmp(&Xmp::parse(BOTH.as_bytes()).unwrap());
        expect_that!(regions.size, some(eq((4288, 2848))));
        // The one out of the picture is passed over.
        assert_that!(regions.list, len(eq(3)));
        let [face, focus, tree] = regions.list.as_slice() else {
            unreachable!()
        };
        expect_true!(near(face, [0.5, 0.25, 0.06, 0.09]));
        expect_that!(face.kind, some(eq(RegionKind::Face)));
        expect_that!(face.name.as_deref(), some(eq("Ada")));
        // A circle's width is of the shorter side.
        expect_true!(near(focus, [0.5, 0.5, 284.8 / 4288.0, 0.1]));
        expect_that!(focus.kind, some(eq(RegionKind::Focus)));
        // One in pixels, of a kind that is not one of the standard's.
        expect_true!(near(tree, [0.25, 0.25, 0.1, 0.2]));
        expect_that!(tree.kind, none());
        expect_that!(tree.name.as_deref(), some(eq("Oak")));
        // What is not understood is written again.
        let mut xmp = Xmp::default();
        regions.write_to(&mut xmp);
        let text = xmp.to_sidecar().unwrap();
        expect_that!(text, contains_substring("EvaluatedUsed"));
        expect_that!(text, contains_substring("Tree"));
        expect_that!(
            text,
            contains_substring("http://www.metadataworkinggroup.com/schemas/regions/")
        );
        let again = Regions::from_xmp(&Xmp::parse(text.as_bytes()).unwrap());
        expect_that!(again.list, len(eq(3)));
        for (a, b) in again.list.iter().zip(&regions.list) {
            expect_true!(near(a, [b.x, b.y, b.width, b.height]));
            expect_that!((&a.name, a.kind), eq((&b.name, b.kind)));
        }
    }

    #[gtest]
    fn microsofts_are_read_and_kept_up() {
        let mut xmp = Xmp::default();
        let mut face = Region::face(0.4, 0.3, 0.2, 0.1, Some("Bo")).write_microsoft();
        face.name = "li".to_owned();
        let list = XmpValue::Array(ArrayKind::Bag, vec![face]);
        let info = XmpValue::Struct(vec![Property::new(MPRI, "Regions", list)]);
        xmp.set(Property::new(MP, "RegionInfo", info));
        let mut regions = Regions::from_xmp(&xmp);
        assert_that!(regions.list, len(eq(1)));
        expect_true!(near(&regions.list[0], [0.4, 0.3, 0.2, 0.1]));
        expect_that!(regions.list[0].name.as_deref(), some(eq("Bo")));

        // A change is in both, and a pet is no person.
        regions.list[0].name = Some("Cy".to_owned());
        let mut pet = Region::new(0.5, 0.5, 0.1, 0.1);
        pet.kind = Some(RegionKind::Pet);
        regions.list.push(pet);
        regions.write_to(&mut xmp);
        let own = xmp.get(MP, "RegionInfo").unwrap().field(MPRI, "Regions");
        assert_that!(own.unwrap().items(), len(eq(1)));
        let own = Region::read_microsoft(&own.unwrap().items()[0]).unwrap();
        expect_that!(own.name.as_deref(), some(eq("Cy")));
        expect_that!(Regions::from_xmp(&xmp).list, len(eq(2)));

        Regions::default().write_to(&mut xmp);
        expect_that!(xmp.properties, is_empty());
    }

    /// Each orientation puts a region where it puts the pixels under it, and there is a way back.
    #[gtest]
    #[rstest]
    fn a_region_turns_with_its_picture(#[values(1, 2, 3, 4, 5, 6, 7, 8)] orientation: u16) {
        // A mark over columns 1 and 2 of row 0, of 6 x 4.
        let mut pixels = vec![0u8; 24];
        pixels[1] = 1;
        pixels[2] = 1;
        let (w, h, turned) = crate::orient::upright(6, 4, 1, pixels, orientation);
        let regions = one(Region::new(2.0 / 6.0, 0.5 / 4.0, 2.0 / 6.0, 1.0 / 4.0));
        let upright = regions.upright(orientation);
        let r = &upright.list[0];
        for (i, &v) in turned.iter().enumerate() {
            let x = ((i % w) as f64 + 0.5) / w as f64;
            let y = ((i / w) as f64 + 0.5) / h as f64;
            let inside = (x - r.x).abs() < r.width / 2.0 && (y - r.y).abs() < r.height / 2.0;
            expect_that!(inside, eq(v == 1), "{x} {y}");
        }
        expect_that!(
            upright.size,
            some(eq(if orientation > 4 {
                (400, 600)
            } else {
                (600, 400)
            }))
        );
        let back = upright.stored(orientation);
        expect_that!(back.size, eq(regions.size));
        let r = &regions.list[0];
        expect_true!(near(&back.list[0], [r.x, r.y, r.width, r.height]));
    }

    #[gtest]
    fn a_crop_keeps_what_has_its_middle_in_it() {
        let mut regions = one(Region::new(0.5, 0.5, 0.2, 0.2));
        regions.list.push(Region::new(0.3, 0.5, 0.2, 0.2));
        regions.list.push(Region::new(0.2, 0.5, 0.2, 0.2));
        let cut = regions.cropped([0.25, 0.25, 0.5, 0.5]);
        expect_that!(cut.size, some(eq((300, 200))));
        assert_that!(cut.list, len(eq(2)));
        expect_true!(near(&cut.list[0], [0.5, 0.5, 0.4, 0.4]));
        // From 0.2 to 0.4 of the whole: what is left of 0.25 is cut off.
        expect_true!(near(&cut.list[1], [0.15, 0.5, 0.3, 0.4]));
    }

    #[gtest]
    fn those_of_a_picture_cropped_since_are_told() {
        let regions = one(Region::new(0.5, 0.5, 0.1, 0.1));
        expect_true!(regions.fit(3000, 2000));
        expect_true!(regions.fit(3000, 1990));
        expect_false!(regions.fit(400, 600));
        expect_false!(regions.fit(3000, 1800));
        expect_true!(Regions::default().fit(1, 9));
    }

    #[gtest]
    fn what_is_no_place_is_not_written() {
        let mut xmp = Xmp::default();
        for bad in [
            Region::new(f64::NAN, 0.5, 0.1, 0.1),
            Region::new(0.5, 1.2, 0.1, 0.1),
            Region::new(0.5, 0.5, -0.1, 0.1),
            Region::new(0.5, 0.5, 0.1, f64::INFINITY),
        ] {
            one(bad).write_to(&mut xmp);
            expect_that!(xmp.properties, is_empty());
        }
        expect_that!(plain(-1e-9), eq("0"));
        expect_that!(plain(10.0), eq("10"));
        expect_that!(plain(0.25), eq("0.25"));
    }
}
