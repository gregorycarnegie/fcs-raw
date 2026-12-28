//! Sidecars: XMP files beside photos, which are left as they are.

use super::xmp::{Property, Xmp, ns};
use crate::edit::DevelopParams;
use crate::{Error, Result};
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

/// Larger than any sidecar: what is this long is another file.
const MAX_SIZE: u64 = 64 << 20;

/// The XMP file beside a photo.
///
/// ```no_run
/// use fcs_raw::metadata::{Editorial, Field, Sidecar};
///
/// let mut sidecar = Sidecar::open(Sidecar::find("photo.nef"))?;
/// let mut editorial = Editorial::from_xmp(&sidecar.xmp);
/// editorial.set(Field::Rating, 5);
/// editorial.write_to(&mut sidecar.xmp)?;
/// sidecar.save()?;
/// # Ok::<(), fcs_raw::Error>(())
/// ```
#[derive(Clone, Debug)]
pub struct Sidecar {
    path: PathBuf,
    /// The file as it was read or last written; `None` if there was none.
    before: Option<Vec<u8>>,
    /// What it says, to change and then [`save`](Sidecar::save).
    pub xmp: Xmp,
}

impl Sidecar {
    /// Where programs put the sidecar of `photo`: Adobe's and most others at `photo.xmp`,
    /// darktable and digiKam at `photo.nef.xmp`.
    pub fn paths(photo: impl AsRef<Path>) -> [PathBuf; 2] {
        let photo = photo.as_ref();
        let mut whole = OsString::from(photo);
        whole.push(".xmp");
        [photo.with_extension("xmp"), whole.into()]
    }

    /// The first of [`Sidecar::paths`] there is a file at, or the first if there is none. Photos
    /// whose names differ by their extension alone, such as a raw file and its JPEG, share that.
    pub fn find(photo: impl AsRef<Path>) -> PathBuf {
        let [first, second] = Self::paths(photo);
        match !first.is_file() && second.is_file() {
            true => second,
            false => first,
        }
    }

    /// Reads the sidecar at `path`, or starts an empty one if there is no file. One that does not
    /// read is an error, so that it is never written over.
    pub fn open(path: impl Into<PathBuf>) -> Result<Self> {
        let path = path.into();
        let before = contents(&path)?;
        let xmp = match &before {
            Some(bytes) => Xmp::parse(bytes)?,
            None => Xmp::default(),
        };
        Ok(Self { path, before, xmp })
    }

    /// Where it is.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Writes [`Sidecar::xmp`] in the file's place. Whatever stops it, the file is the old one or
    /// the new one, whole. If another program has changed the file since it was read, that is
    /// [`Error::Changed`] and the file is left alone: [`Sidecar::open`] it again, and make the
    /// change to that.
    pub fn save(&mut self) -> Result<()> {
        let text = self.xmp.to_sidecar()?.into_bytes();
        if self.before.as_ref() != Some(&text) {
            replace(&self.path, self.before.as_deref(), |file| {
                file.write_all(&text)
            })?;
            self.before = Some(text);
        }
        Ok(())
    }
}

fn contents(path: &Path) -> Result<Option<Vec<u8>>> {
    match fs::metadata(path) {
        Ok(m) if m.len() > MAX_SIZE => {
            let message = format!("sidecar of {} bytes is too large", m.len());
            Err(Error::TooLarge(message))
        }
        Ok(_) => Ok(Some(fs::read(path).map_err(|e| failed(path, &e))?)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(failed(path, &e)),
    }
}

fn failed(path: &Path, e: &io::Error) -> Error {
    Error::Io(format!("{}: {e}", path.display()))
}

/// Puts what `write` writes at `path`, where `before` must still be.
///
/// It goes to a file beside it first, and takes its name once it is on the disk. shortcut: a
/// change by another program between the last look and the renaming is lost; a lock would need
/// the other to heed it.
fn replace(
    path: &Path,
    before: Option<&[u8]>,
    write: impl FnOnce(&mut File) -> io::Result<()>,
) -> Result<()> {
    static COUNT: AtomicU32 = AtomicU32::new(0);
    // A link's file is replaced, not the link.
    let path = &fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    let mut name = path.file_name().unwrap_or_default().to_owned();
    let unique = COUNT.fetch_add(1, Ordering::Relaxed);
    name.push(format!(".{}-{unique}.tmp", std::process::id()));
    let temporary = path.with_file_name(name);
    let io = |e: io::Error| failed(&temporary, &e);
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)
        .map_err(io)?;
    let done = write(&mut file)
        .and_then(|()| file.sync_all())
        .map_err(io)
        .and_then(|()| {
            drop(file);
            if let Ok(old) = fs::metadata(path) {
                fs::set_permissions(&temporary, old.permissions()).map_err(io)?;
            }
            if contents(path)?.as_deref() != before {
                let message = format!("{} was changed by another program", path.display());
                return Err(Error::Changed(message));
            }
            fs::rename(&temporary, path).map_err(|e| failed(path, &e))
        });
    if done.is_err() {
        // It is this call's own, and of no use to anyone.
        let _ = fs::remove_file(&temporary);
    }
    done
}

/// The property that holds a recipe.
const RECIPE: &str = "Develop";

impl Xmp {
    /// The edit recipe this crate stored in it; `None` without one. An error is for one of a
    /// later version, or a damaged one: it can still be kept, or taken out by its name,
    /// `Develop` of [`ns::FCS_RAW`].
    pub fn recipe(&self) -> Result<Option<DevelopParams>> {
        let text = self.text(ns::FCS_RAW, RECIPE);
        text.map(DevelopParams::from_json).transpose()
    }

    /// Stores an edit recipe, with the version of its settings. Other programs keep it but do
    /// not follow it, and what they store of their own edits is left as it is.
    pub fn set_recipe(&mut self, params: &DevelopParams) {
        self.set(Property::text(ns::FCS_RAW, RECIPE, &params.to_json()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metadata::{Editorial, Field};
    use googletest::prelude::*;

    /// A directory of its own, gone with the test.
    struct Place(PathBuf);

    impl Place {
        fn new(name: &str) -> Self {
            let id = std::process::id();
            let place = std::env::temp_dir().join(format!("fcs-raw-{name}-{id}"));
            fs::create_dir_all(&place).unwrap();
            Self(place)
        }

        fn files(&self) -> Vec<String> {
            let all = fs::read_dir(&self.0).unwrap();
            let mut all: Vec<_> = all
                .map(|f| f.unwrap().file_name().into_string().unwrap())
                .collect();
            all.sort();
            all
        }
    }

    impl Drop for Place {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn rated(sidecar: &mut Sidecar, stars: i32) {
        let mut e = Editorial::from_xmp(&sidecar.xmp);
        e.set(Field::Rating, stars);
        e.write_to(&mut sidecar.xmp).unwrap();
    }

    #[gtest]
    fn a_sidecar_is_found_changed_and_read_again() {
        let place = Place::new("find");
        let photo = place.0.join("a.nef");
        let [adobe, other] = Sidecar::paths(&photo);
        expect_that!(Sidecar::find(&photo), eq(&adobe));
        fs::write(&other, Xmp::default().to_sidecar().unwrap()).unwrap();
        expect_that!(Sidecar::find(&photo), eq(&other));

        let mut sidecar = Sidecar::open(&adobe).unwrap();
        rated(&mut sidecar, 3);
        let params = DevelopParams {
            exposure: 0.5,
            ..Default::default()
        };
        sidecar.xmp.set_recipe(&params);
        sidecar.save().unwrap();
        expect_that!(Sidecar::find(&photo), eq(&adobe));
        rated(&mut sidecar, 4);
        sidecar.save().unwrap();
        let back = Sidecar::open(&adobe).unwrap();
        expect_that!(back.xmp, eq(&sidecar.xmp));
        expect_that!(back.xmp.recipe(), ok(some(eq(&params))));
        expect_that!(place.files(), len(eq(2)));
    }

    #[gtest]
    fn a_later_recipe_is_kept_but_not_followed() {
        let mut xmp = Xmp::default();
        expect_that!(xmp.recipe(), ok(none()));
        let later = Property::text(ns::FCS_RAW, RECIPE, r#"{"version":999}"#);
        xmp.set(later.clone());
        expect_that!(xmp.recipe(), err(anything()));
        let back = Xmp::parse(xmp.to_sidecar().unwrap().as_bytes()).unwrap();
        expect_that!(back.properties, elements_are![eq(&later)]);
    }

    #[gtest]
    fn another_programs_change_is_not_written_over() {
        let place = Place::new("changed");
        let path = place.0.join("a.xmp");
        let mut mine = Sidecar::open(&path).unwrap();
        let mut theirs = Sidecar::open(&path).unwrap();
        rated(&mut theirs, 1);
        theirs.save().unwrap();
        rated(&mut mine, 5);
        expect_that!(mine.save(), err(matches_pattern!(Error::Changed(_))));
        let now = Sidecar::open(&path).unwrap();
        expect_that!(now.xmp, eq(&theirs.xmp));
        // Nor is a file taken away brought back.
        fs::remove_file(&path).unwrap();
        rated(&mut theirs, 2);
        expect_that!(theirs.save(), err(matches_pattern!(Error::Changed(_))));
        expect_that!(place.files(), is_empty());
    }

    #[gtest]
    fn an_interrupted_write_leaves_the_old_file() {
        let place = Place::new("cut");
        let path = place.0.join("a.xmp");
        fs::write(&path, "old").unwrap();
        let cut = replace(&path, Some(b"old"), |file| {
            file.write_all(b"ne")?;
            Err(io::Error::other("the disk is full"))
        });
        expect_that!(cut, err(matches_pattern!(Error::Io(_))));
        expect_that!(fs::read(&path).unwrap(), eq(b"old"));
        expect_that!(place.files(), elements_are![eq("a.xmp")]);
        // One cut off by a crash is in nobody's way.
        fs::write(place.0.join("a.xmp.1-0.tmp"), "ne").unwrap();
        replace(&path, Some(b"old"), |f| f.write_all(b"new")).unwrap();
        expect_that!(fs::read(&path).unwrap(), eq(b"new"));
    }

    #[gtest]
    fn a_file_that_is_no_sidecar_is_refused() {
        let place = Place::new("bad");
        let path = place.0.join("a.xmp");
        fs::write(&path, "<x:xmpmeta").unwrap();
        expect_that!(Sidecar::open(&path), err(anything()));
        expect_that!(Sidecar::open(&place.0), err(anything()));
    }
}
