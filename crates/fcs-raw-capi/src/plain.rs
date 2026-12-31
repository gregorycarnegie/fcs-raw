//! fcs-raw's values as JSON, for the languages it is called from. No name here changes its meaning in
//! a major version, and new ones may be added.

mod more;

pub use more::{
    alpha, capabilities, checked, dng, find, grey, lens, light, lut, proof, recorded, scopes,
    updated,
};

use fcs_raw::edit::{Control, DevelopParams, Display, Editor, HdrDisplay, View};
use fcs_raw::export::{Chroma, Codec, Export, Picture, Samples};
use fcs_raw::metadata::{Editorial, Field, FieldValue, Keep, Metadata, Place, Redact, Xmp};
use fcs_raw::{ColorSpace, Error, IccProfile, IccTransform, Inspection, Raw, Result, Shot};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

/// The number of `error`'s kind. See `fcs_raw.h`.
pub fn code(error: &Error) -> i32 {
    match error {
        Error::Unrecognized(_) => crate::FCS_UNRECOGNIZED,
        Error::Unsupported(_) => crate::FCS_UNSUPPORTED,
        Error::TooLarge(_) => crate::FCS_TOO_LARGE,
        Error::Damaged(_) => crate::FCS_DAMAGED,
        Error::Inconsistent(_) => crate::FCS_INCONSISTENT,
        Error::Cancelled(_) => crate::FCS_CANCELLED,
        Error::Io(_) => crate::FCS_IO,
        Error::Changed(_) => crate::FCS_CHANGED,
        _ => crate::FCS_OTHER,
    }
}

fn read<'a, T: Deserialize<'a> + Default>(json: &'a str, what: &str) -> Result<T> {
    if json.trim().is_empty() {
        return Ok(T::default());
    }
    serde_json::from_str(json).map_err(|e| Error::Inconsistent(format!("{what}: {e}")))
}

/// The settings `json` has, or the defaults if it is empty.
pub fn recipe(json: &str) -> Result<DevelopParams> {
    match json.trim().is_empty() {
        true => Ok(DevelopParams::default()),
        false => DevelopParams::from_json(json),
    }
}

/// A [`View`] as JSON.
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Seen {
    longest: Option<usize>,
    region: Option<(usize, usize, usize, usize)>,
    space: Option<String>,
}

const SPACES: [(&str, ColorSpace); 11] = [
    ("srgb", ColorSpace::Srgb),
    ("display_p3", ColorSpace::DisplayP3),
    ("adobe_rgb", ColorSpace::AdobeRgb),
    ("linear_srgb", ColorSpace::LinearSrgb),
    ("linear_display_p3", ColorSpace::LinearDisplayP3),
    ("linear_rec2020", ColorSpace::LinearRec2020),
    ("linear_prophoto", ColorSpace::LinearProPhoto),
    ("acescg", ColorSpace::AcesCg),
    ("aces2065_1", ColorSpace::Aces2065_1),
    ("rec2100_pq", ColorSpace::Rec2100Pq),
    ("rec2100_hlg", ColorSpace::Rec2100Hlg),
];

/// The view `json` has: `longest`, a number of pixels; `region`, four of them; `space`, a name.
pub fn view(json: &str) -> Result<View> {
    let seen: Seen = read(json, "view")?;
    let mut view = seen.longest.map_or(View::full(), View::fit);
    if let Some(region) = seen.region {
        view = view.region(region);
    }
    if let Some(name) = seen.space {
        view = view.space(space_of(&name)?);
    }
    Ok(view)
}

fn space_of(name: &str) -> Result<ColorSpace> {
    let space = SPACES.iter().find(|(own, _)| *own == name);
    let unknown = || Error::Inconsistent(format!("there is no colour space {name:?}"));
    Ok(space.ok_or_else(unknown)?.1)
}

fn refused(what: &str, name: &str) -> Error {
    Error::Inconsistent(format!("no {what} {name:?}"))
}

fn keep_of(name: Option<&str>) -> Result<Keep> {
    Ok(match name {
        None | Some("all") => Keep::All,
        Some("rights") => Keep::Rights,
        Some("nothing") => Keep::Nothing,
        Some(other) => return Err(refused("part to keep", other)),
    })
}

fn redact_of(names: &[String]) -> Result<Redact> {
    let mut redact = Redact::default();
    for what in names {
        match what.as_str() {
            "location" => redact.location = true,
            "identifiers" => redact.identifiers = true,
            other => return Err(refused("part to redact", other)),
        }
    }
    Ok(redact)
}

/// How to export, as JSON.
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Exported {
    format: String,
    quality: Option<u8>,
    compress: Option<bool>,
    bits: Option<u8>,
    keep: Option<String>,
    redact: Vec<String>,
    profile: Option<bool>,
    chroma: Option<String>,
    progressive: bool,
    gain_map: Option<f32>,
    intent: Option<String>,
    black_point: Option<bool>,
}

/// Renders the photo of `editor`, and makes a file of it as the JSON `options` says: `format`, one
/// of `jpeg`, `png`, `tiff`, `jxl` and `exr`; `quality` of a JPEG, 90 if not said; `compress`, for TIFF; `bits`,
/// 8, 16 or 32; `keep`, one of `all`, `rights` and `nothing` of `about`; `redact`, a list of `location` and
/// `identifiers`; `profile`, whether to have one; and for a JPEG `chroma`, one of `full`, `half_width` and
/// `half`, `progressive`, and `gain_map`, for how many cd/m² of an HDR display.
///
/// `exr`, of 16 bits if not said, and a TIFF of 32 have the scene's light, before any tone curve.
///
/// With an ICC profile, `icc`, the file is in that device's colours, by `intent` and `black_point` as for
/// a [`proof`].
pub fn export(
    editor: &Editor,
    about: &Metadata,
    params: &DevelopParams,
    view: &View,
    options: &str,
    icc: Option<&[u8]>,
    control: &Control,
) -> Result<Vec<u8>> {
    let o: Exported = read(options, "export")?;
    let (codec, most) = match o.format.as_str() {
        "jpeg" => (
            Codec::Jpeg {
                quality: o.quality.unwrap_or(90),
            },
            8,
        ),
        "png" => (Codec::Png, 16),
        "tiff" => (
            Codec::Tiff {
                compress: o.compress.unwrap_or(true),
            },
            16,
        ),
        "jxl" => (Codec::JpegXl, 16),
        "exr" => (
            Codec::OpenExr {
                half: o.bits != Some(32),
            },
            16,
        ),
        other => return Err(refused("format", other)),
    };
    let mut export = Export::new(codec)
        .metadata(about)
        .keep(keep_of(o.keep.as_deref())?)
        .redact(redact_of(&o.redact)?)
        .profile(o.profile.unwrap_or(true))
        .progressive(o.progressive);
    if let Some(chroma) = o.chroma.as_deref() {
        export = export.chroma(match chroma {
            "full" => Chroma::Full,
            "half_width" => Chroma::HalfWidth,
            "half" => Chroma::Half,
            other => return Err(refused("chroma", other)),
        });
    }
    let bits = o.bits.unwrap_or(most);
    let exr = matches!(codec, Codec::OpenExr { .. });
    if !matches!(bits, 8 | 16 | 32) || (exr && bits == 8) {
        return Err(Error::Inconsistent(format!(
            "samples have no {bits} bits there"
        )));
    }
    if let Some(icc) = icc {
        if o.gain_map.is_some() || exr || bits == 32 {
            return Err(Error::Inconsistent(
                "a device's colours are of 8 or 16 bits, without a gain map".into(),
            ));
        }
        let profile = IccProfile::new(icc)?;
        let intent = more::intent(o.intent.as_deref())?;
        let to = IccTransform::new(&profile, intent, o.black_point.unwrap_or(true))?;
        // The widest space there is, for the device to choose from.
        let view = view.space(ColorSpace::LinearProPhoto);
        let image = editor.render(params, &view, control)?;
        let (w, h) = (image.width, image.height);
        return match bits {
            8 => {
                let samples = to.to_8(&image)?;
                export.encode(&Picture::device(w, h, Samples::Eight(&samples), &profile))
            }
            _ => {
                let samples = to.to_16(&image)?;
                export.encode(&Picture::device(w, h, Samples::Sixteen(&samples), &profile))
            }
        };
    }
    let hdr = o.gain_map.map(|nits| {
        let mut params = params.clone();
        params.display = Display::Hdr(HdrDisplay::from_nits(nits));
        editor.render(&params, &view.space(ColorSpace::LinearRec2020), control)
    });
    let hdr = hdr.transpose()?;
    let encode = |picture: Picture| match &hdr {
        Some(hdr) => export.encode(&picture.hdr(hdr)),
        None => export.encode(&picture),
    };
    match bits {
        _ if exr || bits == 32 => {
            let light = editor.render_linear(params, view, control)?;
            encode(Picture::linear(&light))
        }
        8 => {
            let image = editor.render_rgb8(params, view, control)?;
            encode(Picture::rgb8(&image, view.space))
        }
        _ => {
            let image = editor.render_rgb16(params, view, control)?;
            encode(Picture::rgb16(&image, view.space))
        }
    }
}

fn shot(shot: &Shot) -> Value {
    json!({
        "make": shot.make,
        "model": shot.model,
        "lens": shot.lens,
        "iso": shot.iso,
        "shutter": shot.shutter,
        "aperture": shot.aperture,
        "taken": shot.taken,
    })
}

fn named(value: impl std::fmt::Debug) -> String {
    format!("{value:?}")
}

/// What a file holds: see [`fcs_raw::inspect`].
pub fn inspection(i: &Inspection) -> Value {
    let previews = i.previews.iter().map(|p| {
        json!({
            "width": p.width,
            "height": p.height,
            "encoding": named(p.encoding),
            "color": named(p.color),
            "orientation": p.orientation,
        })
    });
    json!({
        "format": named(i.format),
        "bzip2": i.bzip2,
        "width": i.size.map(|s| s.0),
        "height": i.size.map(|s| s.1),
        "source": i.source.as_ref().map(named),
        "orientation": i.orientation,
        "shot": shot(&i.shot),
        "previews": previews.collect::<Vec<_>>(),
        "warnings": i.warnings.iter().map(named).collect::<Vec<_>>(),
    })
}

/// What a file says of its photo: see [`fcs_raw::metadata::read`]. Its tags one by one are not in it.
pub fn metadata(m: &Metadata) -> Value {
    let gps = m.gps.as_ref().map(|g| {
        json!({
            "fix": g.fix,
            "latitude": g.latitude,
            "longitude": g.longitude,
            "altitude": g.altitude,
            "direction": g.direction.map(|d| d.degrees),
            "date": g.date,
            "time": g.time,
        })
    });
    let when = |t: &Option<fcs_raw::metadata::Moment>| t.as_ref().map(ToString::to_string);
    json!({
        "shot": shot(&m.shot),
        "focal_length": m.focal_length,
        "focal_length_35mm": m.focal_length_35mm,
        "exposure_bias": m.exposure_bias,
        "program": m.program.map(named),
        "metering": m.metering.map(named),
        "white_balance": m.white_balance.map(named),
        "taken": when(&m.taken),
        "digitized": when(&m.digitized),
        "modified": when(&m.modified),
        "gps": gps,
        "artist": m.artist,
        "copyright": m.copyright,
        "description": m.description,
        "software": m.software,
        "body_serial": m.body_serial,
        "lens_serial": m.lens_serial,
        "shutter_count": m.camera.shutter_count,
        "firmware": m.camera.firmware,
        "fields": fields(&m.editorial),
    })
}

/// The name of a field here: `RightsUrl` is `rights_url`.
fn name_of(field: Field) -> String {
    let mut out = String::new();
    for c in format!("{field:?}").chars() {
        if c.is_uppercase() && !out.is_empty() {
            out.push('_');
        }
        out.extend(c.to_lowercase());
    }
    out
}

/// What people say of a photo, by field.
pub fn fields(said: &Editorial) -> Value {
    let value = |v: &FieldValue| match v {
        FieldValue::Number(v) => json!(v),
        FieldValue::Text(v) => json!(v),
        FieldValue::List(v) => json!(v),
        FieldValue::Alternatives(v) => json!(v.iter().cloned().collect::<BTreeMap<_, _>>()),
        FieldValue::Places(v) => v.iter().map(place).collect(),
        FieldValue::Point(north, east) => json!([north, east]),
        _ => Value::Null,
    };
    said.iter()
        .map(|(field, v)| (name_of(field), value(v)))
        .collect::<Map<_, _>>()
        .into()
}

fn place(p: &Place) -> Value {
    json!({
        "name": p.name,
        "sublocation": p.sublocation,
        "city": p.city,
        "state": p.state,
        "country": p.country,
    })
}

/// What a sidecar has: `recipe`, the settings, or null; and `fields`.
pub fn sidecar(xmp: &Xmp) -> Result<Value> {
    let recipe = xmp.recipe()?.map(|p| p.to_json());
    let recipe: Option<Value> = recipe.and_then(|text| serde_json::from_str(&text).ok());
    Ok(json!({ "recipe": recipe, "fields": fields(&Editorial::from_xmp(xmp)) }))
}

/// Changes a sidecar as the JSON `change` says: `recipe`, whole; and `fields`, each a number, a text, a
/// list of texts, or null to take it out. What is not named stays. Nothing is changed on an error.
pub fn change(xmp: &mut Xmp, change: &str) -> Result<()> {
    #[derive(Default, Deserialize)]
    #[serde(default, deny_unknown_fields)]
    struct Change {
        recipe: Option<Value>,
        fields: Map<String, Value>,
    }
    let change: Change = read(change, "change")?;
    let mut new = xmp.clone();
    if let Some(wanted) = change.recipe {
        // One of a later release is not to be written over.
        new.recipe()?;
        new.set_recipe(&recipe(&wanted.to_string())?);
    }
    let mut said = Editorial::from_xmp(&new);
    for (name, value) in change.fields {
        let field = Field::ALL.iter().copied().find(|f| name_of(*f) == name);
        let bad = || Error::Inconsistent(format!("field {name:?} is not to be set to {value}"));
        let field = field.ok_or_else(bad)?;
        let value = match &value {
            Value::Null => {
                said.remove(field);
                continue;
            }
            Value::Number(v) => {
                let v = v.as_i64().and_then(|v| i32::try_from(v).ok());
                FieldValue::Number(v.ok_or_else(bad)?)
            }
            Value::String(v) => FieldValue::Text(v.clone()),
            Value::Array(all) => {
                let texts = all.iter().map(|v| v.as_str().map(str::to_owned));
                FieldValue::List(texts.collect::<Option<_>>().ok_or_else(bad)?)
            }
            _ => return Err(bad()),
        };
        said.set(field, value);
    }
    said.write_to(&mut new)?;
    *xmp = new;
    Ok(())
}

/// The samples of `raw` as they were decoded: floats if it has them.
pub fn samples(raw: &Raw) -> std::result::Result<&[f32], &[u16]> {
    raw.floats.as_deref().ok_or(&raw.data)
}
