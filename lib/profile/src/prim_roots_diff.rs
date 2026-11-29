//! THE OLD-VERSUS-NEW DIFFERENTIAL TESTS of the AO_DATA/AO_HOME resolvers this crate
//! carried and that moved to `fndn_prim::place`: each test runs the copy as it stood
//! (its expression over the world's variables) and the place call that replaced it over
//! the roots matrix (`fndn_prim::fixtures::place_cases`); they may differ only by the
//! expected divergences of class roots (fndn-prim fixtures/expected-divergences.tsv).
#[allow(unused_imports)]
use std::path::{Path, PathBuf};

use fndn_prim::fixtures::{assert_roots_divergences, PlaceCase};
use fndn_prim::place::Roots;

const KINDS: &[(&str, &str)] = &[("aoenv", "ao.env is not read"), ("test", "under a test the live /dat/ao"), ("blank", "a blank AO_DATA or AO_HOME is taken as given")];

fn roots(w: &PlaceCase) -> Roots {
    Roots::resolve(&|k| w.var(k), &|p| w.read(p), w.exe.as_deref())
}

#[test]
fn lib_default_config_path() {
    // lib/profile/src/lib.rs default_config_path (H_DEF:empty)
    assert_roots_divergences("roots", "op/base lib/profile lib.rs default_config_path", |w| PathBuf::from(w.var("AO_HOME").filter(|v| !v.is_empty()).unwrap_or_else(|| "/appl/ao".into())), |w| fndn_prim::place::ao_home(&|k| w.var(k)), KINDS);
}
