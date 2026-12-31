//! What an editor is given beside its photo and asked besides pictures, and files made without a render.

use super::{change, keep_of, read, recipe, redact_of, refused, space_of};
use fcs_raw::edit::{
    Alpha, Control, Dependency, DevelopParams, Editor, Lut, Problem, Proof, Resource, Scopes,
    Shooting, View, as_shot, find_named, grey_card,
};
use fcs_raw::export::Dng;
use fcs_raw::metadata::{
    CredentialsChange, Gps, GpsChange, Metadata, MetadataPlace, TimeChange, Update,
};
use fcs_raw::{
    ColorProfile, Error, IccProfile, IccTransform, Intent, LensProfile, Raw, Rect, Result,
};
use serde::Deserialize;
use serde_json::{Map, Value, json};

fn text(bytes: &[u8]) -> Result<&str> {
    std::str::from_utf8(bytes).map_err(|e| Error::Inconsistent(format!("not UTF-8: {e}")))
}

/// How a photo was taken and which lens to look for, where the file is not to be asked.
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Taken {
    lens: Option<String>,
    focal_length: Option<f32>,
    aperture: Option<f32>,
    distance: Option<f32>,
    crop_factor: Option<f32>,
    straighten: bool,
}

/// The lens profile in `file`, an Adobe LCP or a file of Lensfun's database, for the photo `raw`. The JSON
/// `options` may say `lens`, its name in Lensfun's; `focal_length`, `aperture`, `distance` in metres and
/// `crop_factor`, in place of what the photo's own file says; and `straighten`, for a fisheye of
/// Lensfun's.
pub fn lens(file: &[u8], options: &str, raw: &Raw, about: &Metadata) -> Result<LensProfile> {
    let o: Taken = read(options, "lens")?;
    let xml = text(file)?;
    let missing = |what: &str| Error::Inconsistent(format!("the photo does not say its {what}"));
    let focal = o.focal_length.or(about.focal_length.map(|v| v as f32));
    let focal = focal.ok_or_else(|| missing("focal_length"))?;
    // 36 x 24 mm where the file does not say what the length would be on that.
    let own = about.focal_length_35mm.map(|v| v as f32 / focal);
    let shooting = Shooting {
        focal_length: focal,
        aperture: o
            .aperture
            .or(about.shot.aperture.map(|v| v as f32))
            .ok_or_else(|| missing("aperture"))?,
        distance: o.distance.unwrap_or(f32::INFINITY),
        crop_factor: o.crop_factor.or(own).unwrap_or(1.0),
    };
    let size = (raw.crop.2, raw.crop.3);
    if !xml.contains("<lensdatabase") {
        return LensProfile::from_lcp(xml, shooting, size);
    }
    let name = o.lens.or_else(|| about.shot.lens.clone());
    let name = name.ok_or_else(|| missing("lens"))?;
    match o.straighten {
        true => LensProfile::straight_from_lensfun(xml, &name, shooting, size),
        false => LensProfile::from_lensfun(xml, &name, shooting, size),
    }
}

/// The lookup table in `file`, a `.cube`, by the name that a recipe calls it.
pub fn lut(name: &str, file: &[u8]) -> Result<Lut> {
    Lut::from_cube(name, text(file)?)
}

/// A mask of `width` by `height`, row by row, of 0 to 1.
pub fn alpha(width: usize, height: usize, samples: &[f32]) -> Result<Alpha> {
    Alpha::new(width, height, samples.to_vec())
}

fn problem(problem: Problem) -> &'static str {
    match problem {
        Problem::Missing => "missing",
        Problem::Changed => "changed",
        Problem::Ambiguous => "ambiguous",
        Problem::Incompatible => "incompatible",
        _ => "other",
    }
}

/// Which of `files` is the profile that `params` were made with: `{"index": 1}`, or
/// `{"problem": "changed"}`, one of `missing`, `changed`, `ambiguous` and `incompatible`. `kind` is `profile`,
/// for DCP files; `lens`, whose files are read as [`lens`] does by `options`; or `lut`, for `.cube` files.
pub fn find(
    editor: &Editor,
    about: &Metadata,
    params: &DevelopParams,
    kind: &str,
    files: &[&[u8]],
    options: &str,
) -> Result<Value> {
    let raw = editor.raw();
    let made_with = params.made_with.as_ref();
    let nothing = || Error::Inconsistent(format!("the recipe names no {kind}"));
    let found = match kind {
        "profile" => {
            let among: Result<Vec<_>> = files.iter().map(|f| ColorProfile::from_dcp(f)).collect();
            let among = among?;
            match (made_with.and_then(|m| m.profile.as_ref()), &params.profile) {
                (Some(wanted), _) => wanted.find_profile(&among, raw),
                (None, Some(name)) => find_named(name, &among, raw),
                (None, None) => return Err(nothing()),
            }
        }
        "lens" => {
            let wanted: &Resource = made_with
                .and_then(|m| m.lens.as_ref())
                .ok_or_else(nothing)?;
            let among: Result<Vec<_>> =
                files.iter().map(|f| lens(f, options, raw, about)).collect();
            wanted.find_lens(&among?)
        }
        "lut" => {
            let wanted = made_with.and_then(|m| m.lut.as_ref()).ok_or_else(nothing)?;
            // A `.cube` has no name of its own that a recipe knows, so what is in it decides.
            let among: Result<Vec<_>> = files.iter().map(|f| lut(&wanted.name, f)).collect();
            wanted.find_lut(&among?)
        }
        other => return Err(refused("kind of profile", other)),
    };
    Ok(match found {
        Ok(index) => json!({ "index": index }),
        Err(e) => json!({ "problem": problem(e) }),
    })
}

/// What keeps `editor` from rendering `params` as they were made, `problems`, each with its `kind`, `name`,
/// `problem` and a `message` for people; and whose `colors` they give the picture, null where that cannot
/// be said for the problems.
pub fn checked(editor: &Editor, params: &DevelopParams) -> Value {
    let found = editor.problems(params);
    let problems = found.iter().map(|d| {
        let (kind, name, what) = match d {
            Dependency::Profile(name, p) => ("profile", name.as_str(), *p),
            Dependency::Lens(name, p) => ("lens", name.as_str(), *p),
            Dependency::Alpha(name, p) => ("alpha", name.as_str(), *p),
            Dependency::Lut(name, p) => ("lut", name.as_str(), *p),
            Dependency::Denoiser(name, p) => ("denoiser", name.as_str(), *p),
            _ => ("other", "", Problem::Missing),
        };
        json!({ "kind": kind, "name": name, "problem": problem(what), "message": d.to_string() })
    });
    let colors = editor.profile_used(params).ok().map(|used| {
        json!({
            "source": format!("{:?}", used.source).to_lowercase(),
            "name": used.name,
            "given": used.given,
        })
    });
    json!({ "problems": problems.collect::<Vec<_>>(), "colors": colors })
}

/// The photo's own light as `{"temperature": 5200, "tint": 3}`, or null if it is not known.
pub fn light(raw: &Raw) -> Value {
    as_shot(raw).map_or(
        Value::Null,
        |(temperature, tint)| json!({ "temperature": temperature, "tint": tint }),
    )
}

/// What a recipe's `white_balance` is to be for an area to be grey: left, top, width and height in fractions of
/// the upright picture, as [`Editor::to_upright`] gives and masks have. See [`grey_card`].
pub fn grey(raw: &Raw, params: &DevelopParams, area: [f32; 4]) -> Result<Value> {
    let balance = grey_card(raw, stored(raw, params, area)?)?;
    serde_json::to_value(balance).map_err(|e| Error::Inconsistent(e.to_string()))
}

/// What is not for each pixel of `scopes`: `histogram`, three of 256 numbers; `luminance`, one; and
/// `parade`, of `columns` columns.
pub fn scopes(scopes: &Scopes) -> Value {
    json!({
        "histogram": scopes.histogram.iter().map(|h| h.to_vec()).collect::<Vec<_>>(),
        "luminance": scopes.luminance.to_vec(),
        "columns": scopes.columns,
        "parade": scopes.parade,
    })
}

/// The part of the active area that `area` of the upright picture is.
fn stored(raw: &Raw, params: &DevelopParams, [x, y, w, h]: [f32; 4]) -> Result<Rect> {
    // As EXIF's numbers turn a picture.
    let place = |[u, v]: [f32; 2]| match params.frame.orientation.unwrap_or(raw.orientation) {
        2 => [1.0 - u, v],
        3 => [1.0 - u, 1.0 - v],
        4 => [u, 1.0 - v],
        5 => [v, u],
        6 => [v, 1.0 - u],
        7 => [1.0 - v, 1.0 - u],
        8 => [1.0 - v, u],
        _ => [u, v],
    };
    let ends = [[x, y], [x + w, y + h]];
    if !(w > 0.0 && h > 0.0 && ends.iter().flatten().all(|v| (0.0..=1.0).contains(v))) {
        return Err(Error::Inconsistent("grey area leaves the picture".into()));
    }
    let [a, b] = ends.map(place);
    let (left, top, width, height) = raw.crop;
    let across = [a[0].min(b[0]), a[0].max(b[0])].map(|v| (v * width as f32).round() as u32);
    let down = [a[1].min(b[1]), a[1].max(b[1])].map(|v| (v * height as f32).round() as u32);
    Ok((
        left + across[0],
        top + down[0],
        across[1] - across[0],
        down[1] - down[0],
    ))
}

pub(super) fn intent(name: Option<&str>) -> Result<Intent> {
    Ok(match name {
        None | Some("relative") => Intent::Relative,
        Some("perceptual") => Intent::Perceptual,
        Some("saturation") => Intent::Saturation,
        Some("absolute") => Intent::Absolute,
        Some(other) => return Err(refused("rendering intent", other)),
    })
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Proofed {
    intent: Option<String>,
    black_point: Option<bool>,
    paper: bool,
    display: Option<String>,
    far: Option<f32>,
    paint: Option<[u8; 3]>,
}

/// The picture as the device of the ICC profile `icc` would show it, on a display. `options` is JSON:
/// `intent`, one of `relative`, `perceptual`, `saturation` and `absolute`; `black_point`, true unless said;
/// `paper`, whether to show its white; `display`, the name of a colour space, sRGB unless said; `far`, how
/// many ΔE00 out of reach counts as out of gamut, 2 unless said; and `paint`, a colour to show that in.
pub fn proof(
    editor: &Editor,
    params: &DevelopParams,
    view: &View,
    icc: &[u8],
    options: &str,
    control: &Control,
) -> Result<Proof> {
    let o: Proofed = read(options, "proof")?;
    let display = IccProfile::of(space_of(o.display.as_deref().unwrap_or("srgb"))?);
    let transform = IccTransform::proof(
        &IccProfile::new(icc)?,
        intent(o.intent.as_deref())?,
        o.black_point.unwrap_or(true),
        &display,
        o.paper,
    )?;
    let far = o.far.unwrap_or(2.0);
    let mut proof = editor.render_proof(params, view, control, &transform, far)?;
    if let Some(color) = o.paint {
        proof.paint(&color)?;
    }
    Ok(proof)
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Digital {
    compress: bool,
    lens: bool,
    keep: Option<String>,
    redact: Vec<String>,
}

/// A DNG of the photo's samples. `options` is JSON: `compress`; `lens`, whether what the file says of the
/// lens goes along as corrections; and `keep` and `redact` as for an export.
pub fn dng(raw: &Raw, about: &Metadata, options: &str) -> Result<Vec<u8>> {
    let o: Digital = read(options, "dng")?;
    let dng = Dng::new().metadata(about).keep(keep_of(o.keep.as_deref())?);
    let dng = dng.redact(redact_of(&o.redact)?);
    dng.compressed(o.compress).lens(o.lens).encode(raw)
}

/// What can be done with a file: whether it `opens`, from a `sensor`'s samples, can be saved as `dng`, and
/// where changes to its `metadata` go: `copy`, `signed_copy` or `sidecar`, and then `why`.
pub fn capabilities(bytes: &[u8]) -> Result<Value> {
    let can = fcs_raw::metadata::capabilities(bytes)?;
    let (place, why) = match &can.metadata {
        MetadataPlace::Copy => ("copy", None),
        MetadataPlace::SignedCopy => ("signed_copy", None),
        MetadataPlace::Sidecar(why) => ("sidecar", Some(why)),
        _ => ("other", None),
    };
    Ok(json!({
        "opens": can.opens,
        "sensor": can.source.is_some_and(|s| s.is_sensor()),
        "dng": can.dng,
        "metadata": place,
        "why": why,
    }))
}

/// What is said, null too.
fn told<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Option<Value>, D::Error> {
    Value::deserialize(d).map(Some)
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Changed {
    recipe: Option<Value>,
    fields: Map<String, Value>,
    #[serde(deserialize_with = "told")]
    taken: Option<Value>,
    shift: Option<i64>,
    offset: Option<i32>,
    #[serde(deserialize_with = "told")]
    gps: Option<Value>,
    credentials: Option<String>,
    redact: Vec<String>,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Somewhere {
    latitude: Option<f64>,
    longitude: Option<f64>,
    altitude: Option<f64>,
}

/// A copy of the file `bytes` with its metadata changed as the JSON `change` says: `recipe` and `fields` as
/// for a sidecar; `taken`, a time such as `2026-12-31T23:59:59+01:00`, or null to take it out; `shift`, by how
/// many seconds to move it; `offset`, how many minutes the clock was ahead of UTC; `gps`, `latitude`,
/// `longitude` and `altitude`, or null; `credentials`, `refuse`, `remove` or `keep`; and `redact`, a list.
pub fn updated(bytes: &[u8], wanted: &str) -> Result<Vec<u8>> {
    let c: Changed = read(wanted, "change")?;
    let mut update = Update::default();
    update.time = match (&c.taken, c.shift) {
        (Some(_), Some(_)) => {
            return Err(Error::Inconsistent("taken and shift are both said".into()));
        }
        (None, None) => TimeChange::Keep,
        (None, Some(seconds)) => TimeChange::Shift(seconds),
        (Some(Value::Null), None) => TimeChange::Clear,
        (Some(Value::String(text)), None) => TimeChange::Set(text.parse()?),
        (Some(other), None) => return Err(refused("time", &other.to_string())),
    };
    update.offset = c.offset;
    update.gps = match c.gps {
        None => GpsChange::Keep,
        Some(Value::Null) => GpsChange::Clear,
        Some(place) => {
            let place: Somewhere = read(&place.to_string(), "gps")?;
            let mut gps = Gps::default();
            (gps.latitude, gps.longitude) = (place.latitude, place.longitude);
            gps.altitude = place.altitude;
            GpsChange::Set(gps)
        }
    };
    update.credentials = match c.credentials.as_deref() {
        None | Some("refuse") => CredentialsChange::Refuse,
        Some("remove") => CredentialsChange::Remove,
        Some("keep") => CredentialsChange::Keep,
        Some(other) => return Err(refused("way with credentials", other)),
    };
    update.redact = redact_of(&c.redact)?;
    let said = json!({ "recipe": c.recipe, "fields": c.fields }).to_string();
    update.apply(bytes, |xmp| change(xmp, &said))
}

/// `params` with what `editor` renders them by, as JSON.
pub fn recorded(editor: &Editor, json: &str) -> Result<String> {
    Ok(editor.recorded(&recipe(json)?)?.to_json())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[path = "../../../../../photo.rs"]
    mod photo;

    #[test]
    fn a_grey_area_is_where_the_picture_shows_it() {
        let mut raw = fcs_raw::decode(&photo::dng()).unwrap();
        let (x, y, w, h) = raw.crop;
        // The stored picture's top left corner, a tenth by a fifth of it.
        let corner = (
            x,
            y,
            (w as f32 / 10.0).round() as u32,
            (h as f32 / 5.0).round() as u32,
        );
        let shown = [
            [0.0, 0.0, 0.1, 0.2],
            [0.9, 0.0, 0.1, 0.2],
            [0.9, 0.8, 0.1, 0.2],
            [0.0, 0.8, 0.1, 0.2],
            [0.0, 0.0, 0.2, 0.1],
            [0.8, 0.0, 0.2, 0.1],
            [0.8, 0.9, 0.2, 0.1],
            [0.0, 0.9, 0.2, 0.1],
        ];
        let params = DevelopParams::default();
        for (orientation, area) in (1..).zip(shown) {
            raw.orientation = orientation;
            assert_eq!(
                stored(&raw, &params, area).unwrap(),
                corner,
                "{orientation}"
            );
        }
        for wrong in [
            [0.5, 0.5, 0.6, 0.1],
            [0.5, 0.5, 0.0, 0.1],
            [f32::NAN, 0.0, 0.1, 0.1],
        ] {
            assert!(stored(&raw, &params, wrong).is_err());
        }
    }
}
