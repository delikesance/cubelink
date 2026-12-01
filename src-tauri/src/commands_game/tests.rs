mod instances;
mod logs;
mod stop;
mod switch;

use super::logs::MAX_BATCH_LINES;
use super::*;
use crate::state::lock;
use crate::state::test_support::test_state;
use core_lib::types::{Loader, LoaderSpec};
use std::time::Duration;

fn vanilla() -> LoaderSpec {
    LoaderSpec { loader: Loader::Vanilla, version: String::new() }
}

fn login(st: &AppState) {
    st.auth_offline_login("Joueur").unwrap();
}
