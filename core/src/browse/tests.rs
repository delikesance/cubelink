use super::*;
use crate::mods::{self, Provenance};
use crate::providers::curseforge_api::CfApi;
use crate::providers::modrinth_api::ModrinthClient;
use crate::providers::modrinth_dl::DlOptions;
use crate::store::index::StoreIndex;
use crate::types::LoaderSpec;
use crate::types::{Error, Instance, Loader, PackOrigin, Result};
use serde_json::json;
use sha2::{Digest, Sha512};
use std::path::PathBuf;
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

pub(super) fn providers(mr: &MockServer, cf: &MockServer) -> Providers {
    Providers {
        modrinth: ModrinthClient::with_base_url(format!("{}/v2", mr.uri()), "test"),
        cf: CfApi::with_base(cf.uri(), "k"),
        allow_loopback: true,
    }
}

pub(super) fn sha512(b: &[u8]) -> String {
    hex::encode(Sha512::digest(b))
}

pub(super) fn inst(loader: Loader) -> Instance {
    Instance {
        id: "i1".into(),
        name: "t".into(),
        minecraft: "1.20.1".into(),
        loader: LoaderSpec { loader, version: "1".into() },
        ram_mb: 2048,
        mod_count: 0,
        java_path: None,
        jvm_args: String::new(),
        wrapper: String::new(),
        art: None,
        pack: None,
    }
}

pub(super) struct Env {
    _d: tempfile::TempDir,
    store: PathBuf,
    index: StoreIndex,
    game: PathBuf,
}

pub(super) fn env() -> Env {
    let d = tempfile::tempdir().unwrap();
    let store = d.path().join("store");
    std::fs::create_dir_all(&store).unwrap();
    let index = StoreIndex::open(store.join("index.sqlite")).unwrap();
    let game = d.path().join("inst").join("minecraft");
    std::fs::create_dir_all(&game).unwrap();
    Env { _d: d, store, index, game }
}

pub(super) fn dlo() -> DlOptions {
    DlOptions { attempts: 1, ..Default::default() }
}

pub(super) fn input(source: BrowseSource, id: &str, kind: BrowseKind) -> BrowseInstallInput {
    BrowseInstallInput { source, id: id.into(), kind, version_id: None, instance_id: Some("i1".into()), ram_mb: None }
}

pub(super) async fn serve(s: &MockServer, p: &str, body: &[u8]) {
    Mock::given(method("GET"))
        .and(path(p.to_string()))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(body.to_vec()))
        .mount(s)
        .await;
}

pub(super) fn mr_version(
    s: &MockServer,
    id: &str,
    project: &str,
    file: &str,
    body: &[u8],
    deps: serde_json::Value,
    date: &str,
) -> serde_json::Value {
    json!({"id": id, "project_id": project, "name": format!("v {id}"), "version_number": "1", "date_published": date,
               "game_versions": ["1.20.1"], "loaders": ["fabric"],
               "files": [{"url": format!("{}/cdn/{file}", s.uri()), "filename": file, "primary": true, "size": body.len(),
                          "hashes": {"sha1": "", "sha512": sha512(body)}}],
               "dependencies": deps})
}

mod install;
mod install_packs;
mod modpack;
mod search;
mod url_policy;
