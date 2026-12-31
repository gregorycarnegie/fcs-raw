//! What people say of a photo (its rating, keywords, caption, rights and places), from wherever
//! it is said, and which of those counts.

use super::xmp::{ArrayKind, Property, Xmp, XmpValue, ns};
use crate::{Error, Result, xml};
use std::collections::BTreeMap;

/// Something people say of a photo. Each names the XMP property it is, IPTC's names among them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum Field {
    /// Stars, 0 to 5: `xmp:Rating`.
    Rating,
    /// 1 for a picked photo, -1 for a rejected one, 0 for neither: `xmpDM:pick`, digiKam's
    /// `PickLabel`, or a rating of -1.
    Pick,
    /// A colour, in the words of the program that set it: `xmp:Label`.
    Label,
    /// `dc:title`, by language.
    Title,
    /// `photoshop:Headline`.
    Headline,
    /// `dc:description`, by language.
    Caption,
    /// `dc:subject`.
    Keywords,
    /// `lr:hierarchicalSubject`: keywords with those they belong to, `Place|Europe|Paris`.
    Hierarchies,
    /// Who took it: `dc:creator`.
    Creators,
    /// `photoshop:AuthorsPosition`.
    CreatorTitle,
    /// `photoshop:CaptionWriter`.
    CaptionWriter,
    /// The copyright notice: `dc:rights`, by language.
    Rights,
    /// `xmpRights:UsageTerms`, by language.
    UsageTerms,
    /// `xmpRights:WebStatement`.
    RightsUrl,
    /// `photoshop:Credit`.
    Credit,
    /// `photoshop:Source`.
    Source,
    /// `photoshop:Instructions`.
    Instructions,
    /// `photoshop:TransmissionReference`: IPTC's Job Id.
    Job,
    /// When what it shows was made or seen: `photoshop:DateCreated`.
    Created,
    /// `Iptc4xmpCore:Location`.
    Sublocation,
    /// `photoshop:City`.
    City,
    /// `photoshop:State`: a state or province.
    State,
    /// `photoshop:Country`.
    Country,
    /// `Iptc4xmpCore:CountryCode`, of ISO 3166.
    CountryCode,
    /// `Iptc4xmpCore:Scene`: IPTC's codes.
    Scenes,
    /// `Iptc4xmpCore:SubjectCode`: IPTC's codes.
    Subjects,
    /// `Iptc4xmpCore:IntellectualGenre`.
    Genre,
    /// `Iptc4xmpExt:PersonInImage`.
    People,
    /// `Iptc4xmpExt:OrganisationInImageName`.
    Organisations,
    /// `Iptc4xmpExt:Event`, by language.
    Event,
    /// `Iptc4xmpExt:LocationCreated`: where the camera was.
    CreatedAt,
    /// `Iptc4xmpExt:LocationShown`: what places it shows.
    Shown,
    /// `Iptc4xmpExt:DigitalSourceType`: IPTC's URI for how it was made, AI among them.
    SourceType,
    /// `exif:GPSLatitude` and `exif:GPSLongitude`: degrees north and east.
    Position,
    /// `plus:ModelReleaseStatus`: PLUS's URI for whether the people it shows agreed, such as
    /// `http://ns.useplus.org/ldf/vocab/MR-UMR` for all of them.
    ModelRelease,
    /// `plus:ModelReleaseID`: the numbers of their releases.
    ModelReleaseIds,
    /// `Iptc4xmpExt:AddlModelInfo`: more about them.
    ModelInfo,
    /// `Iptc4xmpExt:ModelAge`: how old each was, in years.
    ModelAges,
    /// `plus:PropertyReleaseStatus`: PLUS's URI for whether the owners of what it shows agreed.
    PropertyRelease,
    /// `plus:PropertyReleaseID`: the numbers of their releases.
    PropertyReleaseIds,
    /// `Iptc4xmpExt:ArtworkOrObject`: works of art it shows.
    Artworks,
    /// `plus:CopyrightOwner`: whose it is.
    Owners,
    /// `plus:Licensor`: who gives licences for it.
    Licensors,
    /// `plus:DataMining`: PLUS's URI for whether programs may learn from it.
    DataMining,
    /// `plus:OtherConstraints`, by language: what else a licence asks for.
    Constraints,
}

/// What a [`Field`]'s values are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Number,
    Text,
    List,
    Alternatives,
    Places,
    Point,
    Artworks,
    Owners,
    Licensors,
}

/// A [`Field`]'s value.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum FieldValue {
    /// Of a rating or a pick.
    Number(i32),
    /// Text, and a date as ISO 8601 has it.
    Text(String),
    /// Texts, whose order counts only for creators.
    List(Vec<String>),
    /// One text in several languages, by each one's code; `x-default` is for anyone else.
    Alternatives(Vec<(String, String)>),
    /// Places.
    Places(Vec<Place>),
    /// Degrees north and east.
    Point(f64, f64),
    /// Works of art.
    Artworks(Vec<Artwork>),
    /// Owners of the copyright.
    Owners(Vec<Owner>),
    /// Those who give licences.
    Licensors(Vec<Licensor>),
}

/// A place, as IPTC has one. What a field does not say is empty.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Place {
    /// The place's own name.
    pub name: String,
    /// A part of the city, or a place out of any.
    pub sublocation: String,
    /// The city.
    pub city: String,
    /// The state or province.
    pub state: String,
    /// The country.
    pub country: String,
    /// The country's code of ISO 3166.
    pub country_code: String,
    /// The part of the world.
    pub region: String,
}

/// A work of art or another object that a photo shows, as IPTC has one. What a field does not say
/// is empty.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Artwork {
    /// Its title.
    pub title: String,
    /// Who made it, by name.
    pub creators: Vec<String>,
    /// When it was made, as far as that is known.
    pub date: String,
    /// The museum or collection that has it.
    pub source: String,
    /// Its number there.
    pub inventory: String,
    /// Its own copyright notice.
    pub copyright: String,
}

/// Whose a photo's copyright is, as PLUS has it. What a field does not say is empty.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Owner {
    /// The person's or company's name.
    pub name: String,
    /// PLUS's ID for them.
    pub id: String,
}

/// Who gives licences for a photo, as PLUS has it. What a field does not say is empty.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Licensor {
    /// The person's or company's name.
    pub name: String,
    /// PLUS's ID for them.
    pub id: String,
    /// Their web page. Google's image search links to it.
    pub url: String,
    /// Their e-mail address.
    pub email: String,
    /// Their telephone number.
    pub telephone: String,
}

/// A part of a structure's own: a text, one with languages, or several in order.
enum Part<'a> {
    Text(&'a mut String),
    Language(&'a mut String),
    Names(&'a mut Vec<String>),
}

/// What a structure of XMP is read to and written from.
trait Record: Clone + Default + PartialEq {
    const SPACE: &'static str;

    /// Its parts, each by the name XMP has for it.
    fn parts(&mut self) -> Vec<(&'static str, Part<'_>)>;

    /// All that `property` has.
    fn read(property: &Property) -> Vec<Self> {
        let each = property.items().iter().map(|p| {
            let mut out = Self::default();
            for (name, part) in out.parts() {
                let Some(found) = p.field(Self::SPACE, name) else {
                    continue;
                };
                match part {
                    Part::Text(to) | Part::Language(to) => {
                        *to = found.as_text().unwrap_or_default().to_owned();
                    }
                    Part::Names(to) => {
                        let all = found.items().iter().filter_map(Property::as_text);
                        *to = all.map(str::to_owned).collect();
                    }
                }
            }
            out
        });
        each.collect()
    }

    /// `all` as an array, in place of `before`: the fields that this crate has no name for stay.
    fn write(all: &[Self], before: Option<&Property>) -> Vec<Property> {
        let old = before.map(Property::items).unwrap_or_default();
        let each = all.iter().enumerate().map(|(i, one)| {
            let mut fields = match old.get(i).map(|p| &p.value) {
                Some(XmpValue::Struct(fields)) => fields.clone(),
                _ => Vec::new(),
            };
            let mut one = one.clone();
            for (name, part) in one.parts() {
                fields.retain(|p| p.space != Self::SPACE || p.name != name);
                let space = Self::SPACE;
                fields.extend(match part {
                    Part::Text(t) if !t.is_empty() => Some(Property::text(space, name, t)),
                    Part::Language(t) if !t.is_empty() => Some(language_of(space, name, t)),
                    Part::Names(all) if !all.is_empty() => {
                        Some(Property::list(space, name, ArrayKind::Seq, all))
                    }
                    _ => None,
                });
            }
            Property::new(ns::RDF, "li", XmpValue::Struct(fields))
        });
        each.collect()
    }
}

impl Record for Place {
    const SPACE: &'static str = ns::IPTC_EXT;

    fn parts(&mut self) -> Vec<(&'static str, Part<'_>)> {
        vec![
            ("LocationName", Part::Language(&mut self.name)),
            ("Sublocation", Part::Text(&mut self.sublocation)),
            ("City", Part::Text(&mut self.city)),
            ("ProvinceState", Part::Text(&mut self.state)),
            ("CountryName", Part::Text(&mut self.country)),
            ("CountryCode", Part::Text(&mut self.country_code)),
            ("WorldRegion", Part::Text(&mut self.region)),
        ]
    }
}

impl Record for Artwork {
    const SPACE: &'static str = ns::IPTC_EXT;

    fn parts(&mut self) -> Vec<(&'static str, Part<'_>)> {
        vec![
            ("AOTitle", Part::Language(&mut self.title)),
            ("AOCreator", Part::Names(&mut self.creators)),
            ("AODateCreated", Part::Text(&mut self.date)),
            ("AOSource", Part::Text(&mut self.source)),
            ("AOSourceInvNo", Part::Text(&mut self.inventory)),
            ("AOCopyrightNotice", Part::Text(&mut self.copyright)),
        ]
    }
}

impl Record for Owner {
    const SPACE: &'static str = ns::PLUS;

    fn parts(&mut self) -> Vec<(&'static str, Part<'_>)> {
        vec![
            ("CopyrightOwnerName", Part::Text(&mut self.name)),
            ("CopyrightOwnerID", Part::Text(&mut self.id)),
        ]
    }
}

impl Record for Licensor {
    const SPACE: &'static str = ns::PLUS;

    fn parts(&mut self) -> Vec<(&'static str, Part<'_>)> {
        vec![
            ("LicensorName", Part::Text(&mut self.name)),
            ("LicensorID", Part::Text(&mut self.id)),
            ("LicensorURL", Part::Text(&mut self.url)),
            ("LicensorEmail", Part::Text(&mut self.email)),
            ("LicensorTelephone1", Part::Text(&mut self.telephone)),
        ]
    }
}

impl From<&str> for FieldValue {
    fn from(text: &str) -> Self {
        Self::Text(text.to_owned())
    }
}

impl From<String> for FieldValue {
    fn from(text: String) -> Self {
        Self::Text(text)
    }
}

impl From<Vec<String>> for FieldValue {
    fn from(list: Vec<String>) -> Self {
        Self::List(list)
    }
}

impl From<i32> for FieldValue {
    fn from(number: i32) -> Self {
        Self::Number(number)
    }
}

/// The language of the text for whoever has none of the others.
const DEFAULT: &str = "x-default";

impl Field {
    /// Every field, in the order they are listed in.
    pub const ALL: &'static [Self] = {
        use Field::*;
        &[
            Rating,
            Pick,
            Label,
            Title,
            Headline,
            Caption,
            Keywords,
            Hierarchies,
            Creators,
            CreatorTitle,
            CaptionWriter,
            Rights,
            UsageTerms,
            RightsUrl,
            Credit,
            Source,
            Instructions,
            Job,
            Created,
            Sublocation,
            City,
            State,
            Country,
            CountryCode,
            Scenes,
            Subjects,
            Genre,
            People,
            Organisations,
            Event,
            CreatedAt,
            Shown,
            SourceType,
            Position,
            ModelRelease,
            ModelReleaseIds,
            ModelInfo,
            ModelAges,
            PropertyRelease,
            PropertyReleaseIds,
            Artworks,
            Owners,
            Licensors,
            DataMining,
            Constraints,
        ]
    };

    /// Whether it tells where the photo was taken, or where what it shows is.
    pub(super) fn is_place(self) -> bool {
        use Field::*;
        matches!(
            self,
            Sublocation | City | State | Country | CountryCode | CreatedAt | Shown | Position
        )
    }

    pub(super) fn kind(self) -> Kind {
        use Field::*;
        match self {
            Rating | Pick => Kind::Number,
            Title | Caption | Rights | UsageTerms | Event | Constraints => Kind::Alternatives,
            Keywords | Hierarchies | Creators | Scenes | Subjects | People | Organisations
            | ModelReleaseIds | ModelAges | PropertyReleaseIds => Kind::List,
            Artworks => Kind::Artworks,
            Owners => Kind::Owners,
            Licensors => Kind::Licensors,
            CreatedAt | Shown => Kind::Places,
            Position => Kind::Point,
            _ => Kind::Text,
        }
    }

    /// The property it is in XMP.
    fn property(self) -> (&'static str, &'static str) {
        use Field::*;
        use ns::*;
        match self {
            Rating => (XMP, "Rating"),
            Pick => (XMP_DM, "pick"),
            Label => (XMP, "Label"),
            Title => (DC, "title"),
            Headline => (PHOTOSHOP, "Headline"),
            Caption => (DC, "description"),
            Keywords => (DC, "subject"),
            Hierarchies => (LIGHTROOM, "hierarchicalSubject"),
            Creators => (DC, "creator"),
            CreatorTitle => (PHOTOSHOP, "AuthorsPosition"),
            CaptionWriter => (PHOTOSHOP, "CaptionWriter"),
            Rights => (DC, "rights"),
            UsageTerms => (XMP_RIGHTS, "UsageTerms"),
            RightsUrl => (XMP_RIGHTS, "WebStatement"),
            Credit => (PHOTOSHOP, "Credit"),
            Source => (PHOTOSHOP, "Source"),
            Instructions => (PHOTOSHOP, "Instructions"),
            Job => (PHOTOSHOP, "TransmissionReference"),
            Created => (PHOTOSHOP, "DateCreated"),
            Sublocation => (IPTC_CORE, "Location"),
            City => (PHOTOSHOP, "City"),
            State => (PHOTOSHOP, "State"),
            Country => (PHOTOSHOP, "Country"),
            CountryCode => (IPTC_CORE, "CountryCode"),
            Scenes => (IPTC_CORE, "Scene"),
            Subjects => (IPTC_CORE, "SubjectCode"),
            Genre => (IPTC_CORE, "IntellectualGenre"),
            People => (IPTC_EXT, "PersonInImage"),
            Organisations => (IPTC_EXT, "OrganisationInImageName"),
            Event => (IPTC_EXT, "Event"),
            CreatedAt => (IPTC_EXT, "LocationCreated"),
            Shown => (IPTC_EXT, "LocationShown"),
            SourceType => (IPTC_EXT, "DigitalSourceType"),
            Position => (EXIF, "GPSLatitude"),
            ModelRelease => (PLUS, "ModelReleaseStatus"),
            ModelReleaseIds => (PLUS, "ModelReleaseID"),
            ModelInfo => (IPTC_EXT, "AddlModelInfo"),
            ModelAges => (IPTC_EXT, "ModelAge"),
            PropertyRelease => (PLUS, "PropertyReleaseStatus"),
            PropertyReleaseIds => (PLUS, "PropertyReleaseID"),
            Artworks => (IPTC_EXT, "ArtworkOrObject"),
            Owners => (PLUS, "CopyrightOwner"),
            Licensors => (PLUS, "Licensor"),
            DataMining => (PLUS, "DataMining"),
            Constraints => (PLUS, "OtherConstraints"),
        }
    }
}

impl FieldValue {
    /// `texts` as a value of `kind`: the first of them, where it has one.
    pub(super) fn from_texts(kind: Kind, mut texts: Vec<String>) -> Self {
        match kind {
            Kind::List => Self::List(texts),
            Kind::Alternatives => Self::Alternatives(vec![(DEFAULT.to_owned(), texts.remove(0))]),
            _ => Self::Text(texts.remove(0)),
        }
    }

    /// The value as `kind` has it, where it can be told.
    fn of_kind(self, kind: Kind) -> Option<Self> {
        match (kind, self) {
            (Kind::Alternatives, Self::Text(text)) => {
                Some(Self::Alternatives(vec![(DEFAULT.to_owned(), text)]))
            }
            (Kind::List, Self::Text(text)) => Some(Self::List(vec![text])),
            (kind, value) => {
                let fits = matches!(
                    (kind, &value),
                    (Kind::Number, Self::Number(_))
                        | (Kind::Text, Self::Text(_))
                        | (Kind::List, Self::List(_))
                        | (Kind::Alternatives, Self::Alternatives(_))
                        | (Kind::Places, Self::Places(_))
                        | (Kind::Point, Self::Point(..))
                        | (Kind::Artworks, Self::Artworks(_))
                        | (Kind::Owners, Self::Owners(_))
                        | (Kind::Licensors, Self::Licensors(_))
                );
                fits.then_some(value)
            }
        }
    }

    /// Whether it says nothing, as an empty text or list does.
    fn is_blank(&self) -> bool {
        match self {
            Self::Text(t) => t.trim().is_empty(),
            Self::List(l) => l.iter().all(|t| t.trim().is_empty()),
            Self::Alternatives(l) => l.iter().all(|(_, t)| t.trim().is_empty()),
            Self::Places(l) => all_blank(l),
            Self::Artworks(l) => all_blank(l),
            Self::Owners(l) => all_blank(l),
            Self::Licensors(l) => all_blank(l),
            Self::Number(_) => false,
            Self::Point(a, b) => !(a.abs() <= 90.0 && b.abs() <= 180.0),
        }
    }

    /// Its texts: the default one, of several languages.
    pub(super) fn texts(&self) -> Vec<&str> {
        match self {
            Self::Text(t) => vec![t],
            Self::List(l) => l.iter().map(String::as_str).collect(),
            Self::Alternatives(l) => default(l).into_iter().collect(),
            _ => Vec::new(),
        }
    }

    /// Whether both say the same, as far as either can: `room` bytes a text, where one of them
    /// was cut to that.
    pub(super) fn agrees(&self, other: &Self, room: Option<usize>) -> bool {
        let same = |a: &str, b: &str| {
            let (a, b) = (a.trim(), b.trim());
            let cut = |long: &str, short: &str| {
                // As long as there is room for, but for a last letter of up to four bytes.
                room.is_some_and(|n| short.len() + 4 > n && long.starts_with(short))
            };
            a == b || cut(a, b) || cut(b, a)
        };
        match (self, other) {
            (Self::Point(a, b), Self::Point(c, d)) => (a - c).abs() < 2e-5 && (b - d).abs() < 2e-5,
            (Self::Alternatives(a), Self::Alternatives(b)) => match default(a).zip(default(b)) {
                Some((x, y)) if a.len() == 1 || b.len() == 1 => same(x, y),
                _ => a == b,
            },
            (Self::List(a), Self::List(b)) => {
                let within =
                    |a: &[String], b: &[String]| a.iter().all(|x| b.iter().any(|y| same(x, y)));
                within(a, b) && within(b, a)
            }
            (Self::Text(a), Self::Text(b)) => same(a, b),
            _ => self == other,
        }
    }
}

fn all_blank<T: Record>(all: &[T]) -> bool {
    all.iter().all(|p| *p == T::default())
}

/// The text for everyone, or else the first.
fn default(texts: &[(String, String)]) -> Option<&str> {
    let of = texts.iter().find(|(l, _)| l == DEFAULT);
    of.or(texts.first()).map(|(_, t)| t.as_str())
}

/// Whether two ISO 8601 dates agree as far as both go: one can lack the time, its fraction or
/// its offset.
pub(super) fn same_date(a: &str, b: &str) -> bool {
    let parts = |s: &str| -> (String, String) {
        let at = s.find('T').and_then(|t| {
            let zone = s[t..].find(['+', '-', 'Z'])?;
            Some(t + zone)
        });
        let (local, zone) = s.split_at(at.unwrap_or(s.len()));
        let whole = local.split('.').next().unwrap_or_default();
        let zone = if zone == "Z" { "+00:00" } else { zone };
        (whole.to_owned(), zone.to_owned())
    };
    let ((a, za), (b, zb)) = (parts(a.trim()), parts(b.trim()));
    (a.starts_with(&b) || b.starts_with(&a)) && (za == zb || za.is_empty() || zb.is_empty())
}

/// What is said of a photo: a value for each [`Field`] there is one for.
///
/// ```
/// use fcs_raw::metadata::{Editorial, Field, Xmp};
///
/// let mut editorial = Editorial::default();
/// editorial.set(Field::Rating, 4);
/// editorial.set(Field::Caption, "The harbour at dawn");
/// editorial.set(Field::Keywords, vec!["harbour".to_owned(), "dawn".to_owned()]);
/// let mut xmp = Xmp::default();
/// editorial.write_to(&mut xmp)?;
/// assert_eq!(Editorial::from_xmp(&xmp), editorial);
/// # Ok::<(), fcs_raw::Error>(())
/// ```
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Editorial {
    values: BTreeMap<Field, FieldValue>,
}

impl Editorial {
    /// The value of `field`.
    pub fn get(&self, field: Field) -> Option<&FieldValue> {
        self.values.get(&field)
    }

    /// Its fields that have a value.
    pub fn iter(&self) -> impl Iterator<Item = (Field, &FieldValue)> {
        self.values.iter().map(|(f, v)| (*f, v))
    }

    /// Whether nothing is said.
    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    /// Its text, or that for `x-default` of several languages.
    pub fn text(&self, field: Field) -> Option<&str> {
        self.get(field)?.texts().first().copied()
    }

    /// Its texts, none if it has no value.
    pub fn list(&self, field: Field) -> Vec<&str> {
        self.get(field).map(FieldValue::texts).unwrap_or_default()
    }

    /// Its number.
    pub fn number(&self, field: Field) -> Option<i32> {
        match self.get(field)? {
            FieldValue::Number(n) => Some(*n),
            _ => None,
        }
    }

    /// Sets `field`. A text for one that has languages is for `x-default`, in place of all.
    pub fn set(&mut self, field: Field, value: impl Into<FieldValue>) {
        self.values.insert(field, value.into());
        self.normalise(field);
    }

    /// Takes `field` out.
    pub fn remove(&mut self, field: Field) {
        self.values.remove(&field);
    }

    fn normalise(&mut self, field: Field) {
        if let Some(value) = self.values.remove(&field) {
            // One of another kind is kept, for writing to refuse.
            let value = value.clone().of_kind(field.kind()).unwrap_or(value);
            self.values.insert(field, value);
        }
    }

    /// Sets `field` if `value` says anything.
    pub(super) fn put(&mut self, field: Field, value: FieldValue) {
        if !value.is_blank() {
            self.values.insert(field, value);
        }
    }

    /// What a packet says.
    pub fn from_xmp(xmp: &Xmp) -> Self {
        let mut out = Self::default();
        let whole = |space, name| -> Option<i32> {
            let v = xmp.text(space, name)?.trim().parse::<f64>().ok()?;
            v.is_finite().then_some(v.round() as i32)
        };
        let rating = whole(ns::XMP, "Rating").filter(|r| (-1..=5).contains(r));
        let pick = whole(ns::XMP_DM, "pick").filter(|p| (-1..=1).contains(p));
        let digikam = whole(ns::DIGIKAM, "PickLabel").and_then(|p| match p {
            0 | 2 => Some(0), // 2 is one still to be decided
            1 => Some(-1),
            3 => Some(1),
            _ => None,
        });
        // Bridge's way to reject.
        let bridge = rating.filter(|r| *r == -1);
        let stars = rating.filter(|r| *r >= 0);
        for (field, number) in [
            (Field::Rating, stars),
            (Field::Pick, pick.or(digikam).or(bridge)),
        ] {
            out.values
                .extend(number.map(|n| (field, FieldValue::Number(n))));
        }
        for &field in Field::ALL {
            let (space, name) = field.property();
            let Some(property) = xmp.get(space, name) else {
                continue;
            };
            let texts = || {
                let items = property.items().iter();
                items.filter_map(|p| p.as_text().map(str::to_owned))
            };
            let value = match field.kind() {
                Kind::Number => continue,
                Kind::Text => property.as_text().map(FieldValue::from),
                Kind::List => Some(FieldValue::List(texts().collect())),
                Kind::Alternatives => {
                    let items = property.items().iter();
                    let all = items.filter_map(|p| {
                        let language = p.language().unwrap_or(DEFAULT);
                        Some((language.to_owned(), p.as_text()?.to_owned()))
                    });
                    Some(FieldValue::Alternatives(all.collect()))
                }
                Kind::Places => Some(FieldValue::Places(Record::read(property))),
                Kind::Artworks => Some(FieldValue::Artworks(Record::read(property))),
                Kind::Owners => Some(FieldValue::Owners(Record::read(property))),
                Kind::Licensors => Some(FieldValue::Licensors(Record::read(property))),
                Kind::Point => {
                    let angle = |name, letters| degrees(xmp.text(ns::EXIF, name)?, letters);
                    let both =
                        angle("GPSLatitude", ['N', 'S']).zip(angle("GPSLongitude", ['E', 'W']));
                    both.map(|(a, b)| FieldValue::Point(a, b))
                }
            };
            if let Some(value) = value {
                out.put(field, value);
            }
        }
        if !out.values.contains_key(&Field::Hierarchies)
            && let Some(tags) = xmp.get(ns::DIGIKAM, "TagsList")
        {
            let tags = tags.items().iter().filter_map(Property::as_text);
            let tags = tags.map(|t| t.replace('/', "|")).collect();
            out.put(Field::Hierarchies, FieldValue::List(tags));
        }
        if !out.values.contains_key(&Field::Created)
            && let Some(date) = xmp.text(ns::EXIF, "DateTimeOriginal")
        {
            out.put(Field::Created, date.into());
        }
        out
    }

    /// Makes `xmp` say this: what it says otherwise is changed, what this lacks is taken out,
    /// and all else is left as it is. An error is for a value of another kind than its field's.
    pub fn write_to(&self, xmp: &mut Xmp) -> Result<()> {
        let old = Self::from_xmp(xmp);
        for (field, value) in &self.values {
            if value.clone().of_kind(field.kind()).is_none() {
                let message = format!("{field:?} is not to be set to {value:?}");
                return Err(Error::Inconsistent(message));
            }
        }
        for &field in Field::ALL {
            let new = self.get(field).filter(|v| !v.is_blank());
            // A rating of -1 is none here but a pick, and stays.
            if new == old.get(field) {
                continue;
            }
            let (space, name) = field.property();
            let before = xmp.get(space, name).cloned();
            match field {
                // Of its own ways to say so, the one every program but Bridge reads stays true.
                Field::Pick => {
                    if xmp
                        .text(ns::XMP, "Rating")
                        .is_some_and(|r| r.trim() == "-1")
                    {
                        xmp.remove(ns::XMP, "Rating");
                    }
                    if xmp.get(ns::DIGIKAM, "PickLabel").is_some() {
                        let label = match new {
                            Some(FieldValue::Number(1)) => "3",
                            Some(FieldValue::Number(-1)) => "1",
                            _ => "0",
                        };
                        xmp.set(Property::text(ns::DIGIKAM, "PickLabel", label));
                    }
                }
                Field::Hierarchies => {
                    xmp.remove(ns::DIGIKAM, "TagsList");
                }
                Field::Created => {
                    // It stands in for this one; the camera's own time is not to be edited.
                    if new.is_none() && before.is_none() {
                        xmp.remove(ns::EXIF, "DateTimeOriginal");
                    }
                }
                Field::Position => {
                    for name in ["GPSLongitude", "GPSAltitude", "GPSAltitudeRef"] {
                        xmp.remove(ns::EXIF, name);
                    }
                }
                _ => {}
            }
            let Some(new) = new else {
                xmp.remove(space, name);
                continue;
            };
            let kept = |text: &str| {
                let old = before.as_ref().map(Property::items).unwrap_or_default();
                let same = old.iter().find(|p| p.as_text() == Some(text));
                let same = same.filter(|p| p.space == ns::RDF).cloned();
                same.unwrap_or_else(|| Property::item(text))
            };
            let value = match new {
                FieldValue::Number(n) => XmpValue::Text(n.to_string()),
                FieldValue::Text(t) => XmpValue::Text(t.clone()),
                FieldValue::List(list) => {
                    let kind = match field {
                        Field::Creators => ArrayKind::Seq,
                        _ => ArrayKind::Bag,
                    };
                    XmpValue::Array(kind, list.iter().map(|t| kept(t)).collect())
                }
                FieldValue::Alternatives(list) => {
                    // The default goes first: some readers look no further.
                    let mut list: Vec<_> = list.iter().collect();
                    list.sort_by_key(|(language, _)| language != DEFAULT);
                    let items = list.into_iter().map(|(language, text)| {
                        let mut item = Property::item(text);
                        item.qualifiers
                            .push(Property::text(xml::XML, "lang", language));
                        item
                    });
                    XmpValue::Array(ArrayKind::Alt, items.collect())
                }
                FieldValue::Places(all) => {
                    XmpValue::Array(ArrayKind::Bag, Record::write(all, before.as_ref()))
                }
                FieldValue::Artworks(all) => {
                    XmpValue::Array(ArrayKind::Bag, Record::write(all, before.as_ref()))
                }
                // PLUS has the first be the one to ask first.
                FieldValue::Owners(all) => {
                    XmpValue::Array(ArrayKind::Seq, Record::write(all, before.as_ref()))
                }
                FieldValue::Licensors(all) => {
                    XmpValue::Array(ArrayKind::Seq, Record::write(all, before.as_ref()))
                }
                FieldValue::Point(north, east) => {
                    let longitude = coordinate(*east, ['E', 'W']);
                    xmp.set(Property::text(ns::EXIF, "GPSLongitude", &longitude));
                    XmpValue::Text(coordinate(*north, ['N', 'S']))
                }
            };
            let mut property = Property::new(space, name, value);
            if let Some(before) = before {
                property.qualifiers = before.qualifiers;
            }
            xmp.set(property);
        }
        Ok(())
    }
}

/// A property with one text, for every language.
fn language_of(space: &str, name: &str, text: &str) -> Property {
    let mut item = Property::item(text);
    item.qualifiers
        .push(Property::text(xml::XML, "lang", DEFAULT));
    Property::new(space, name, XmpValue::Array(ArrayKind::Alt, vec![item]))
}

/// XMP's `41,24.5N` or `41,24,30N` in degrees, with a minus for the second of `letters`.
fn degrees(text: &str, letters: [char; 2]) -> Option<f64> {
    let text = text.trim();
    let sign = match text.chars().last()? {
        c if c == letters[0] => 1.0,
        c if c == letters[1] => -1.0,
        _ => return None,
    };
    let mut angle = 0.0;
    for (part, by) in text[..text.len() - 1].split(',').zip([1.0, 60.0, 3600.0]) {
        let part = part.trim().parse::<f64>().ok()?;
        angle += Some(part).filter(|v| v.is_finite() && *v >= 0.0)? / by;
    }
    Some(sign * angle)
}

pub(super) fn coordinate(angle: f64, letters: [char; 2]) -> String {
    let letter = letters[usize::from(angle < 0.0)];
    // In whole parts of a minute first, so that none comes out as 60.
    let parts = (angle.abs() * 60.0 * 1e6).round() as u64;
    let (degrees, minutes) = (parts / 60_000_000, parts % 60_000_000);
    format!("{degrees},{:.6}{letter}", minutes as f64 / 1e6)
}

/// Where a value was said.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum Origin {
    /// In a sidecar.
    Sidecar,
    /// In XMP inside the file.
    Xmp,
    /// In legacy IPTC records inside the file.
    Iptc,
    /// In EXIF.
    Exif,
}

/// A field of which a file and its sidecar say more than one thing.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Conflict {
    /// Which.
    pub field: Field,
    /// What each says. The first counts.
    pub values: Vec<(Origin, FieldValue)>,
}

/// What counts of `sources`, given in the order they come before each other in, and where they
/// say different things.
pub(super) fn reconciled(sources: &[(Origin, &Editorial)]) -> (Editorial, Vec<Conflict>) {
    let mut out = Editorial::default();
    let mut conflicts = Vec::new();
    for &field in Field::ALL {
        let mut said: Vec<(Origin, &FieldValue)> = sources
            .iter()
            .filter_map(|(origin, e)| Some((*origin, e.get(field)?)))
            .collect();
        // Cameras write 0 stars, where nobody has rated: not a word against anyone who has.
        if said.len() > 1 && field.kind() == Kind::Number {
            let first = said[0].0;
            said.retain(|(o, v)| *o == first || **v != FieldValue::Number(0));
        }
        let Some(&(_, value)) = said.first() else {
            continue;
        };
        let first = said[0].0;
        let agrees = |(origin, other): &&(Origin, &FieldValue)| {
            let cut = [first, *origin].contains(&Origin::Iptc);
            let room = super::iptc::room(field).filter(|_| cut);
            match (field, value, other) {
                (Field::Created, FieldValue::Text(a), FieldValue::Text(b)) => same_date(a, b),
                _ => value.agrees(other, room),
            }
        };
        if !said.iter().all(|s| agrees(&s)) {
            let values = said.iter().map(|(o, v)| (*o, (*v).clone())).collect();
            conflicts.push(Conflict { field, values });
        }
        // Legacy records cut a text that EXIF may have whole.
        let length = |v: &FieldValue| v.texts().iter().map(|t| t.len()).sum::<usize>();
        let whole = said.iter().filter(agrees).map(|s| s.1);
        let whole = whole.filter(|v| length(v) > length(value) && first == Origin::Iptc);
        let value = whole.max_by_key(|v| length(v)).unwrap_or(value);
        out.values.insert(field, value.clone());
    }
    (out, conflicts)
}

#[cfg(test)]
#[path = "editorial/tests.rs"]
mod more_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use googletest::prelude::*;
    use rstest::rstest;

    fn full() -> Editorial {
        let mut e = Editorial::default();
        for &field in Field::ALL {
            let text = format!("{field:?} <é道>");
            match field.kind() {
                Kind::Number => e.set(field, 1),
                Kind::Text | Kind::List => e.set(field, text),
                Kind::Alternatives => {
                    let all = [(DEFAULT, "a"), ("de", "ß")];
                    let all = all.map(|(l, t)| (l.to_owned(), t.to_owned()));
                    e.set(field, FieldValue::Alternatives(all.to_vec()));
                }
                Kind::Places => {
                    let place = Place {
                        name: "n".into(),
                        city: text,
                        ..Place::default()
                    };
                    e.set(field, FieldValue::Places(vec![place, Place::default()]));
                }
                Kind::Point => e.set(field, FieldValue::Point(-33.856784, 151.215297)),
                Kind::Artworks => {
                    let work = Artwork {
                        title: text,
                        creators: vec!["a".into(), "b".into()],
                        ..Artwork::default()
                    };
                    e.set(field, FieldValue::Artworks(vec![work]));
                }
                Kind::Owners => {
                    let (name, id) = (text, "i".into());
                    e.set(field, FieldValue::Owners(vec![Owner { name, id }]));
                }
                Kind::Licensors => {
                    let one = Licensor {
                        url: text,
                        ..Licensor::default()
                    };
                    e.set(field, FieldValue::Licensors(vec![one]));
                }
            }
        }
        e
    }

    #[gtest]
    fn every_field_survives_a_sidecar_and_can_be_taken_out() {
        let e = full();
        let mut xmp = Xmp::default();
        xmp.set(Property::text("urn:other", "kept", "v"));
        e.write_to(&mut xmp).unwrap();
        let back = Xmp::parse(xmp.to_sidecar().unwrap().as_bytes()).unwrap();
        let read = Editorial::from_xmp(&back);
        expect_that!(e.iter().count(), eq(Field::ALL.len()));
        for (field, value) in e.iter() {
            let other = read.get(field).unwrap();
            expect_true!(value.agrees(other, None), "{field:?}: {other:?}");
        }
        Editorial::default().write_to(&mut xmp).unwrap();
        expect_that!(xmp.properties, len(eq(1)));
    }

    #[gtest]
    fn an_edit_changes_only_its_own_field() {
        let packet = r#"<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"
          xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:xmp="http://ns.adobe.com/xap/1.0/"
          xmlns:digiKam="http://www.digikam.org/ns/1.0/" xmlns:my="urn:mine">
          <rdf:Description xmp:Rating="-1" my:a="1" digiKam:PickLabel="1">
          <dc:subject><rdf:Bag><rdf:li my:sure="9">cat</rdf:li><rdf:li>dog</rdf:li></rdf:Bag></dc:subject>
          <dc:title><rdf:Alt><rdf:li xml:lang="x-default">t</rdf:li><rdf:li xml:lang="fr">u</rdf:li></rdf:Alt></dc:title>
          <digiKam:TagsList><rdf:Seq><rdf:li>animal/cat</rdf:li></rdf:Seq></digiKam:TagsList>
          </rdf:Description></rdf:RDF>"#;
        let xmp = Xmp::parse(packet.as_bytes()).unwrap();
        let mut e = Editorial::from_xmp(&xmp);
        expect_that!(e.number(Field::Pick), some(eq(-1)));
        expect_that!(e.number(Field::Rating), none());
        expect_that!(e.list(Field::Hierarchies), elements_are![eq(&"animal|cat")]);
        let mut same = xmp.clone();
        e.write_to(&mut same).unwrap();
        expect_that!(same, eq(&xmp));

        e.set(Field::Keywords, vec!["cow".to_owned(), "cat".to_owned()]);
        e.set(Field::Pick, 1);
        let mut changed = xmp.clone();
        e.write_to(&mut changed).unwrap();
        let cat = &changed.get(ns::DC, "subject").unwrap().items()[1];
        expect_that!(cat.qualifiers, len(eq(1)));
        expect_that!(changed.text(ns::DIGIKAM, "PickLabel"), some(eq("3")));
        expect_that!(changed.text(ns::XMP, "Rating"), none());
        for (space, name) in [
            (ns::DC, "title"),
            ("urn:mine", "a"),
            (ns::DIGIKAM, "TagsList"),
        ] {
            expect_that!(changed.get(space, name), eq(xmp.get(space, name)));
        }
        expect_that!(Editorial::from_xmp(&changed), eq(&e));
    }

    #[gtest]
    fn a_value_of_another_kind_is_refused() {
        let mut e = Editorial::default();
        e.set(Field::Rating, "five");
        expect_that!(e.write_to(&mut Xmp::default()), err(anything()));
    }

    #[gtest]
    fn the_nearer_source_counts_and_others_are_reported() {
        let of = |pairs: &[(Field, &str)]| {
            let mut e = Editorial::default();
            for (f, t) in pairs {
                e.set(*f, *t);
            }
            e
        };
        let mut sidecar = of(&[(Field::Caption, "new"), (Field::Created, "2020-01-02")]);
        sidecar.set(Field::Rating, 3);
        let mut xmp = of(&[(Field::Caption, "old"), (Field::City, "Rome")]);
        xmp.set(Field::Rating, 0);
        let long = "a".repeat(300);
        let mut iptc = of(&[(Field::Rights, &long[..128]), (Field::City, "Rome ")]);
        iptc.set(Field::Rating, 2);
        let exif = of(&[
            (Field::Rights, &long),
            (Field::Created, "2020-01-02T03:04:05.6+01:00"),
        ]);
        let (all, conflicts) = reconciled(&[
            (Origin::Sidecar, &sidecar),
            (Origin::Xmp, &xmp),
            (Origin::Iptc, &iptc),
            (Origin::Exif, &exif),
        ]);
        expect_that!(all.text(Field::Caption), some(eq("new")));
        expect_that!(all.text(Field::City), some(eq("Rome")));
        expect_that!(all.number(Field::Rating), some(eq(3)));
        let fields: Vec<_> = conflicts
            .iter()
            .map(|c| (c.field, c.values.len()))
            .collect();
        expect_that!(
            fields,
            elements_are![eq(&(Field::Rating, 2)), eq(&(Field::Caption, 2)),]
        );
        expect_that!(all.text(Field::Rights), some(eq(long.as_str())));
    }

    #[rstest]
    #[case("2020-01-02T03:04:05+01:00", "2020-01-02T03:04:05.99", true)]
    #[case("2020-01-02T03:04:05Z", "2020-01-02T03:04:05+00:00", true)]
    #[case("2020-01-02T03:04:05+01:00", "2020-01-02T03:04:05+02:00", false)]
    #[case("2020-01-02", "2020-01-03T03:04:05", false)]
    fn dates_agree_as_far_as_both_go(#[case] a: &str, #[case] b: &str, #[case] same: bool) {
        assert_eq!(same_date(a, b), same);
    }

    #[rstest]
    #[case("41,24.5N", Some(41.0 + 24.5 / 60.0))]
    #[case("41,24,36S", Some(-41.41))]
    #[case("41,24.5E", None)]
    #[case("N", None)]
    #[case("é", None)]
    fn coordinates_are_read(#[case] text: &str, #[case] angle: Option<f64>) {
        let read = degrees(text, ['N', 'S']);
        assert!(read == angle || (read.unwrap() - angle.unwrap()).abs() < 1e-9);
    }
}
