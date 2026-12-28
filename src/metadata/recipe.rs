//! Edit settings, kept in XMP.

use super::xmp::{Property, Xmp, ns};
use crate::Result;
use crate::edit::DevelopParams;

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
    use googletest::prelude::*;

    fn saved(xmp: &Xmp) -> Xmp {
        Xmp::parse(xmp.to_sidecar().unwrap().as_bytes()).unwrap()
    }

    #[gtest]
    fn a_recipe_comes_back_and_a_later_one_is_kept_but_not_followed() {
        let mut xmp = Xmp::default();
        expect_that!(xmp.recipe(), ok(none()));
        let params = DevelopParams {
            exposure: 0.5,
            ..Default::default()
        };
        xmp.set_recipe(&params);
        expect_that!(saved(&xmp).recipe(), ok(some(eq(&params))));
        let later = Property::text(ns::FCS_RAW, RECIPE, r#"{"version":999}"#);
        xmp.set(later.clone());
        expect_that!(xmp.recipe(), err(anything()));
        expect_that!(saved(&xmp).properties, elements_are![eq(&later)]);
    }
}
