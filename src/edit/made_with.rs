//! What an edit was made with besides its photo, so that it gives the same picture on another
//! computer or says why it cannot.

use super::denoiser::Denoiser;
use super::lut::Lut;
use super::mask::Alpha;
use super::params::Rendering;
use crate::develop::color::{HueSatMap, Matrix};
use crate::{ColorProfile, ColorSource, LensProfile, Raw};
use serde::{Deserialize, Serialize};

/// What an edit was made with besides its photo: see
/// [`Editor::recorded`](super::Editor::recorded).
///
/// An edit that has this is rendered with the same or not at all. To render it with what there is
/// instead, set [`DevelopParams::made_with`](super::DevelopParams::made_with) of a copy to `None`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[non_exhaustive]
pub struct MadeWith {
    /// The camera profile given to the editor, when the edit names one.
    pub profile: Option<Resource>,
    /// The lens profile given to the editor.
    pub lens: Option<Resource>,
    /// What the photo's own file said of the lens, when no profile was given.
    pub file_lens: Option<Resource>,
    /// The matrix the crate chose, when there was no camera profile to go by.
    pub colors: Option<Colors>,
    /// The masks given to the editor that the edit names.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub alphas: Vec<Resource>,
    /// The lookup table given to the editor, when the edit names one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lut: Option<Resource>,
    /// [`Lut::domain`] of that, for people: its fingerprint has it too.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lut_domain: Option<[[f32; 3]; 2]>,
    /// The noise reduction given to the editor, when the edit names one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub denoiser: Option<Resource>,
}

/// The colours that were looked up for an edit.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct Colors {
    /// The rendering they were looked up for: another looks them up again.
    pub rendering: Rendering,
    /// Where they came from.
    pub source: ColorSource,
    /// XYZ (under D65) to camera colour, as [`Raw::xyz_to_cam`].
    pub xyz_to_cam: [[f32; 3]; 3],
}

/// A camera or lens profile, by what is in it and not by where it was.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct Resource {
    /// The profile's name for itself.
    pub name: String,
    /// The release it is from, for people: neither kind of file says, so the program that has it
    /// may.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// A hash of all in it that a picture depends on. It tells profiles apart, and is no
    /// protection from one made to have the same.
    pub fingerprint: String,
}

/// Why an edit cannot be rendered as it was made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Problem {
    /// There is no such profile.
    Missing,
    /// The one of that name is not the same, or one is given and the edit was made without.
    Changed,
    /// Several have the name, and none is known to be the one.
    Ambiguous,
    /// It is for another camera.
    Incompatible,
}

/// A profile an edit needs, and what is wrong with it: see
/// [`Editor::problems`](super::Editor::problems).
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Dependency {
    /// The camera profile of this name.
    Profile(String, Problem),
    /// The lens profile of this name.
    Lens(String, Problem),
    /// The mask of this name.
    Alpha(String, Problem),
    /// The lookup table of this name.
    Lut(String, Problem),
    /// The program's own noise reduction of this name.
    Denoiser(String, Problem),
}

impl std::fmt::Display for Dependency {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let (kind, name, problem) = match self {
            Self::Profile(name, problem) => ("colour profile", name, problem),
            Self::Lens(name, problem) => ("lens profile", name, problem),
            Self::Alpha(name, problem) => ("mask", name, problem),
            Self::Lut(name, problem) => ("lookup table", name, problem),
            Self::Denoiser(name, problem) => ("denoiser", name, problem),
        };
        let what = match problem {
            Problem::Missing => "was not given",
            Problem::Changed => "is not the one the edit was made with",
            Problem::Ambiguous => "is one of several of that name",
            Problem::Incompatible => "is for another camera",
        };
        write!(f, "{kind} {name:?} {what}")
    }
}

impl Resource {
    /// `profile`, to be found again.
    pub fn of_profile(profile: &ColorProfile) -> Self {
        Self {
            name: profile.name().unwrap_or_default().into(),
            version: None,
            fingerprint: profile.fingerprint(),
        }
    }

    /// `lens`, to be found again: at the focal length, aperture and size it was read for.
    pub fn of_lens(lens: &LensProfile) -> Self {
        let mut hash = Fingerprint::default();
        hash.text(&lens.name);
        for table in lens.distortion.iter().flatten() {
            hash.floats(table);
        }
        hash.floats(lens.vignetting.as_deref().unwrap_or_default());
        Self {
            name: lens.name.clone(),
            version: None,
            fingerprint: hash.done(),
        }
    }

    /// The mask `alpha`, given to an editor as `name`.
    pub fn of_alpha(name: &str, alpha: &Alpha) -> Self {
        Self {
            name: name.into(),
            version: None,
            fingerprint: alpha.fingerprint(),
        }
    }

    /// The lookup table `lut`.
    pub fn of_lut(lut: &Lut) -> Self {
        Self {
            name: lut.name().into(),
            version: None,
            fingerprint: lut.fingerprint(),
        }
    }

    /// The noise reduction `denoiser`.
    pub fn of_denoiser(denoiser: &dyn Denoiser) -> Self {
        Self {
            name: denoiser.name().into(),
            version: None,
            fingerprint: denoiser.fingerprint(),
        }
    }

    /// Which of `among` is this lookup table.
    pub fn find_lut(&self, among: &[Lut]) -> Result<usize, Problem> {
        let known = Some(self.fingerprint.as_str());
        find(&self.name, known, among.iter().map(Self::of_lut))
    }

    /// Which of `among` is this camera profile, for the photo `raw`.
    pub fn find_profile(&self, among: &[ColorProfile], raw: &Raw) -> Result<usize, Problem> {
        let known = Some(self.fingerprint.as_str());
        let at = find(&self.name, known, among.iter().map(Self::of_profile))?;
        fitting(among, at, raw)
    }

    /// Which of `among` is this lens profile. Read each as the photo was taken first.
    pub fn find_lens(&self, among: &[LensProfile]) -> Result<usize, Problem> {
        let known = Some(self.fingerprint.as_str());
        find(&self.name, known, among.iter().map(Self::of_lens))
    }
}

/// Which of `among` an edit that says only the name of its camera profile was made with, for the
/// photo `raw`: [`DevelopParams::profile`](super::DevelopParams::profile) without a
/// [`MadeWith::profile`].
pub fn find_named(name: &str, among: &[ColorProfile], raw: &Raw) -> Result<usize, Problem> {
    let at = find(name, None, among.iter().map(Resource::of_profile))?;
    fitting(among, at, raw)
}

fn fitting(among: &[ColorProfile], at: usize, raw: &Raw) -> Result<usize, Problem> {
    let fits = among[at].fits(raw);
    fits.then_some(at).ok_or(Problem::Incompatible)
}

/// The one of `among` with the fingerprint; without one to go by, the only one of that name.
fn find(
    name: &str,
    fingerprint: Option<&str>,
    among: impl Iterator<Item = Resource>,
) -> Result<usize, Problem> {
    let mut named: Vec<(usize, String)> = Vec::new();
    for (i, one) in among.enumerate() {
        if fingerprint == Some(one.fingerprint.as_str()) {
            return Ok(i);
        }
        // Copies of one file are one profile.
        if one.name == name && named.iter().all(|(_, print)| *print != one.fingerprint) {
            named.push((i, one.fingerprint));
        }
    }
    match (&named[..], fingerprint) {
        ([], _) => Err(Problem::Missing),
        ([(i, _)], None) => Ok(*i),
        ([_], Some(_)) => Err(Problem::Changed),
        _ => Err(Problem::Ambiguous),
    }
}

/// What is wrong with `given` for an edit made with `wanted`: the name to say, and the problem.
pub(super) fn compared(
    wanted: Option<&Resource>,
    given: Option<Resource>,
) -> Option<(String, Problem)> {
    match (wanted, given) {
        (None, None) => None,
        (Some(wanted), None) => Some((wanted.name.clone(), Problem::Missing)),
        (None, Some(given)) => Some((given.name, Problem::Changed)),
        (Some(wanted), Some(given)) => (wanted.fingerprint != given.fingerprint)
            .then(|| (wanted.name.clone(), Problem::Changed)),
    }
}

/// FNV-1a of 64 bits, over parts whose lengths count too. Saved in edits: it must stay as it is.
pub(crate) struct Fingerprint(u64);

impl Default for Fingerprint {
    fn default() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }
}

impl Fingerprint {
    pub fn bytes(&mut self, bytes: &[u8]) {
        let length = (bytes.len() as u64).to_le_bytes();
        for &b in length.iter().chain(bytes) {
            self.0 = (self.0 ^ u64::from(b)).wrapping_mul(0x100_0000_01b3);
        }
    }

    pub fn text(&mut self, text: &str) {
        self.bytes(text.as_bytes());
    }

    pub fn floats(&mut self, values: &[f32]) {
        // 0 and -0 are the same number.
        let bytes: Vec<u8> = values
            .iter()
            .flat_map(|v| (v + 0.0).to_le_bytes())
            .collect();
        self.bytes(&bytes);
    }

    pub fn matrix(&mut self, matrix: Option<&Matrix>) {
        self.floats(matrix.map_or(&[], |m| m.as_flattened()));
    }

    pub fn map(&mut self, map: Option<&HueSatMap>) {
        let Some(map) = map else {
            return self.bytes(&[]);
        };
        let [h, s, v] = map.divisions;
        self.text(&format!("{h} {s} {v} {}", map.srgb_value));
        self.floats(map.entries.as_flattened());
    }

    pub fn done(&self) -> String {
        format!("{:016x}", self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{RGGB, dcp, scene, sensor, x_trans};
    use super::*;
    use crate::edit::{Control, DevelopParams, Editor, View};
    use crate::{Cfa, Error, RgbF32};
    use googletest::prelude::*;
    use rstest::rstest;

    fn photo(cfa: Cfa) -> Raw {
        let mut raw = sensor(Some(cfa), 60, 48, scene);
        raw.shot.make = Some("Acme".into());
        raw.shot.model = Some("One".into());
        raw.color_source = ColorSource::Matrix;
        raw
    }

    fn lens(corner: f32) -> LensProfile {
        LensProfile {
            name: "Acme 50mm".into(),
            distortion: Some([1.0, 0.99, 1.01].map(|s| vec![1.0, s * 0.97, s * corner])),
            vignetting: Some(vec![1.0, 0.8, 0.6]),
        }
    }

    /// Settings with a crop, a mask and the profile `dcp` makes.
    fn params() -> DevelopParams {
        let json = r#"{"version":1,"profile":"House","exposure":0.3,
            "frame":{"angle":2.0,"crop":[0.2,0.2,0.6,0.6]},
            "local":[{"mask":{"shapes":[{"kind":{"linear":{"from":[0.2,0.1],"to":[0.7,0.8]}}}]},
            "exposure":0.6}]}"#;
        DevelopParams::from_json(json).unwrap()
    }

    fn render(editor: &Editor<&Raw>, params: &DevelopParams) -> crate::Result<RgbF32> {
        editor.render(params, &View::full(), &Control::default())
    }

    fn editor(raw: &Raw, red: u32, corner: f32) -> Editor<&Raw> {
        let mut editor = Editor::new(raw);
        editor.set_profile(Some(dcp(red, "Acme One"))).unwrap();
        editor.set_lens(Some(lens(corner))).unwrap();
        editor
    }

    #[rstest]
    #[case::bayer(Cfa::bayer(RGGB))]
    #[case::x_trans(x_trans())]
    fn a_recorded_edit_renders_with_the_same_profiles_or_not_at_all(#[case] cfa: Cfa) {
        let raw = photo(cfa);
        let here = editor(&raw, 1000, 0.95);
        let saved = here.recorded(&params()).unwrap().to_json();
        let params = DevelopParams::from_json(&saved).unwrap();
        let picture = render(&here, &params).unwrap();
        // What is recorded changes nothing.
        assert_that!(render(&here, &self::params()).unwrap(), eq(&picture));
        let there = editor(&raw, 1000, 0.95);
        assert_that!(there.problems(&params).is_empty(), eq(true));
        assert_that!(render(&there, &params).unwrap(), eq(&picture));

        let name = || "Acme 50mm".to_owned();
        let house = || "House".to_owned();
        let mut without = editor(&raw, 1000, 0.95);
        without.set_lens(None).unwrap();
        let cases = [
            (without, Dependency::Lens(name(), Problem::Missing)),
            (
                editor(&raw, 1000, 0.96),
                Dependency::Lens(name(), Problem::Changed),
            ),
            (
                editor(&raw, 900, 0.95),
                Dependency::Profile(house(), Problem::Changed),
            ),
        ];
        for (other, problem) in cases {
            assert_that!(other.problems(&params), elements_are![eq(&problem)]);
            let refused = render(&other, &params).unwrap_err();
            assert_that!(refused, eq(&Error::Inconsistent(problem.to_string())));
            // Asked to do with what there is, it does; and the edit is as it was.
            let mut fallback = params.clone();
            fallback.made_with = None;
            assert_that!(render(&other, &fallback), ok(not(eq(&picture))));
            assert_that!(params.to_json(), eq(&saved));
        }
        let mut bare = Editor::new(&raw);
        bare.set_lens(Some(lens(0.95))).unwrap();
        let missing = Dependency::Profile(house(), Problem::Missing);
        assert_that!(bare.problems(&params), elements_are![eq(&missing)]);
    }

    #[gtest]
    fn a_lens_matters_only_to_an_edit_that_corrects_it() {
        let mut raw = photo(Cfa::bayer(RGGB));
        raw.lens = Some(lens(0.95));
        let editor = Editor::new(&raw);
        let mut params = editor.recorded(&DevelopParams::default()).unwrap();
        let made_with = params.made_with.clone().unwrap();
        expect_that!(made_with.lens, none());
        expect_that!(
            made_with.file_lens,
            some(eq(&Resource::of_lens(&lens(0.95))))
        );
        // As a later release may read it from the same file; or one is given where none was.
        let mut later = raw.clone();
        later.lens = Some(lens(0.94));
        let changed = [Dependency::Lens("Acme 50mm".into(), Problem::Changed)];
        expect_that!(Editor::new(&later).problems(&params), eq(&changed));
        let mut given = Editor::new(&raw);
        given.set_lens(Some(lens(0.95))).unwrap();
        expect_that!(given.problems(&params), eq(&changed));
        params.optics.vignetting = false;
        expect_that!(given.problems(&params), eq(&changed));
        params.optics.distortion = false;
        expect_that!(given.problems(&params).is_empty(), eq(true));
        params.optics.vignetting = true;
        expect_that!(given.problems(&params), eq(&changed));
    }

    #[gtest]
    fn colours_that_were_looked_up_are_kept() {
        let raw = photo(Cfa::bayer(RGGB));
        let params = Editor::new(&raw)
            .recorded(&DevelopParams::default())
            .unwrap();
        let picture = render(&Editor::new(&raw), &params).unwrap();
        // As another release might look them up.
        let mut later = raw.clone();
        later.color_source = ColorSource::Maker;
        for row in later.xyz_to_cam.iter_mut().flatten() {
            row[0] *= 1.1;
        }
        let editor = Editor::new(&later);
        expect_that!(render(&editor, &params).unwrap(), eq(&picture));
        expect_that!(
            editor.profile_used(&params).unwrap().source,
            eq(ColorSource::Matrix)
        );
        // Recording again keeps them too, and another rendering looks its own up.
        expect_that!(editor.recorded(&params).unwrap(), eq(&params));
        let plain = DevelopParams::default();
        expect_that!(render(&editor, &plain).unwrap(), not(eq(&picture)));
        let neutral = |made_with| DevelopParams {
            rendering: Rendering::Neutral,
            made_with,
            ..DevelopParams::default()
        };
        expect_that!(
            render(&editor, &neutral(params.made_with.clone())).unwrap(),
            eq(&render(&editor, &neutral(None)).unwrap())
        );
    }

    #[gtest]
    fn edits_of_version_0_2_open_and_name_their_profile_alone() {
        let raw = photo(Cfa::bayer(RGGB));
        let old = params();
        expect_that!(old.made_with, none());
        expect_that!(old.to_json(), not(contains_substring("made_with")));
        // Any profile of the name, and any lens, as then.
        expect_that!(editor(&raw, 900, 0.96).problems(&old).is_empty(), eq(true));
        let missing = [Dependency::Profile("House".into(), Problem::Missing)];
        expect_that!(Editor::new(&raw).problems(&old), eq(&missing));
    }

    #[gtest]
    fn a_profile_is_found_among_others() {
        let raw = photo(Cfa::bayer(RGGB));
        let [one, two, other] =
            [(1000, "Acme One"), (900, "Acme One"), (1000, "Acme Two")].map(|(r, c)| dcp(r, c));
        let wanted = Resource::of_profile(&two);
        let find = |among: &[&ColorProfile]| {
            let among: Vec<_> = among.iter().map(|&p| p.clone()).collect();
            (
                wanted.find_profile(&among, &raw),
                find_named("House", &among, &raw),
            )
        };
        use Problem::*;
        expect_that!(find(&[]), eq((Err(Missing), Err(Missing))));
        expect_that!(find(&[&one, &two]), eq((Ok(1), Err(Ambiguous))));
        expect_that!(find(&[&one]), eq((Err(Changed), Ok(0))));
        expect_that!(find(&[&one, &other]), eq((Err(Ambiguous), Err(Ambiguous))));
        // Copies of one file are no question.
        expect_that!(find(&[&two, &two]), eq((Ok(0), Ok(0))));
        expect_that!(
            find_named("House", std::slice::from_ref(&other), &raw),
            eq(Err(Incompatible))
        );
        let foreign = Resource::of_profile(&other);
        expect_that!(
            foreign.find_profile(&[one, other], &raw),
            eq(Err(Incompatible))
        );
        expect_that!(find_named("Home", &[two], &raw), eq(Err(Missing)));
        let lenses = [lens(0.95), lens(0.96)];
        expect_that!(Resource::of_lens(&lenses[1]).find_lens(&lenses), eq(Ok(1)));
        expect_that!(
            Resource::of_lens(&lens(0.9)).find_lens(&lenses),
            eq(Err(Ambiguous))
        );
    }

    /// They are in saved edits: other numbers for the same profiles would have each refused.
    #[gtest]
    fn fingerprints_stay_what_they_were() {
        let camera = Resource::of_profile(&dcp(1000, "Acme One"));
        let lens = Resource::of_lens(&lens(0.95));
        expect_that!(
            [&*camera.fingerprint, &*lens.fingerprint],
            eq(["6a81ef4284c18749", "494a3661e0ce23ae"])
        );
        let nameless = LensProfile {
            name: String::new(),
            distortion: None,
            vignetting: None,
        };
        let zero = |v: f32| LensProfile {
            vignetting: Some(vec![1.0, v]),
            ..nameless.clone()
        };
        expect_that!(
            Resource::of_lens(&zero(0.0)),
            eq(&Resource::of_lens(&zero(-0.0)))
        );
        // Tables count apart from each other.
        expect_that!(
            Resource::of_lens(&zero(1.0)),
            not(eq(&Resource::of_lens(&nameless)))
        );
    }

    #[gtest]
    fn what_a_program_says_of_a_version_stays() {
        let raw = photo(Cfa::bayer(RGGB));
        let here = editor(&raw, 1000, 0.95);
        let mut params = here.recorded(&params()).unwrap();
        let made_with = params.made_with.as_mut().unwrap();
        made_with.lens.as_mut().unwrap().version = Some("Lensfun 0.3.4".into());
        expect_that!(here.recorded(&params).unwrap(), eq(&params));
        let other = editor(&raw, 1000, 0.96).recorded(&DevelopParams {
            made_with: params.made_with.clone(),
            ..self::params()
        });
        expect_that!(
            other.unwrap().made_with.unwrap().lens.unwrap().version,
            none()
        );
    }
}
