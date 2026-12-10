//! The font families and weights an element can use: the two families
//! ferricast ships, then every family the system has.

use std::rc::Rc;

use skia_safe::FontMgr;

use crate::theme::{MONO, SANS};

/// Weights a family is offered in when the system cannot say.
pub const WEIGHTS: [u16; 9] = [100, 200, 300, 400, 500, 600, 700, 800, 900];

thread_local! {
    static FAMILIES: Rc<Vec<String>> = Rc::new(list(FontMgr::default().family_names()));
}

/// Every family, the shipped ones first, then the system's sorted,
/// without repeats. Read once per thread.
#[must_use]
pub fn families() -> Rc<Vec<String>> {
    FAMILIES.with(Rc::clone)
}

/// The shipped families followed by `system`, sorted and deduplicated
/// ignoring case.
fn list(system: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut system: Vec<String> = system
        .into_iter()
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty() && !name.starts_with('.'))
        .filter(|name| !name.eq_ignore_ascii_case(SANS) && !name.eq_ignore_ascii_case(MONO))
        .collect();
    system.sort_by_key(|name| name.to_lowercase());
    system.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    let mut all = vec![SANS.to_owned(), MONO.to_owned()];
    all.extend(system);
    all
}

/// The weights `family` comes in; all of [`WEIGHTS`] when it is one of
/// the shipped ones or the system lists none.
#[must_use]
pub fn weights(family: &str) -> Vec<u16> {
    if family == SANS || family == MONO {
        return WEIGHTS.to_vec();
    }
    let mut set = FontMgr::default().match_family(family);
    let mut found: Vec<u16> = (0..set.count())
        .filter_map(|i| u16::try_from(*set.style(i).0.weight()).ok())
        .filter(|w| (1..=1000).contains(w))
        .collect();
    found.sort_unstable();
    found.dedup();
    if found.is_empty() {
        WEIGHTS.to_vec()
    } else {
        found
    }
}

/// `Regular`, `Bold`, … for a CSS weight.
#[must_use]
pub fn weight_name(weight: u16) -> String {
    let name = match weight {
        100 => "Thin",
        200 => "Extra light",
        300 => "Light",
        400 => "Regular",
        500 => "Medium",
        600 => "Semibold",
        700 => "Bold",
        800 => "Extra bold",
        900 => "Black",
        other => return other.to_string(),
    };
    name.to_owned()
}

/// The families whose name contains `query`, ignoring case.
#[must_use]
pub fn matching<'a>(families: &'a [String], query: &str) -> Vec<&'a String> {
    let query = query.trim().to_lowercase();
    families
        .iter()
        .filter(|name| query.is_empty() || name.to_lowercase().contains(&query))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shipped_families_lead_and_the_rest_is_sorted_once() {
        let list = list(
            [
                "Noto Serif",
                "cantarell",
                "Inter",
                "Cantarell",
                " ",
                ".Hidden",
                "Fira Sans",
            ]
            .map(str::to_owned),
        );
        assert_eq!(
            list,
            [SANS, MONO, "cantarell", "Fira Sans", "Noto Serif"].map(str::to_owned)
        );
        let found = matching(&list, "SERIF");
        assert_eq!(found, [&"Noto Serif".to_owned()]);
        assert_eq!(matching(&list, "").len(), list.len());
        assert_eq!(weight_name(700), "Bold");
        assert_eq!(weight_name(450), "450");
    }
}
