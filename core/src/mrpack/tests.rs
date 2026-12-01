use super::*;
use crate::instance::InstanceStore;
use crate::mods::{self, Provenance};
use crate::providers::curseforge::CfResolver;
use crate::providers::modrinth_dl::DlOptions;
use crate::store::index::StoreIndex;
use crate::types::{Error, Instance, Loader, LoaderSpec, Result};
use sha2::{Digest, Sha512};
use std::fs::File;
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};
use zip::write::SimpleFileOptions;

pub(super) const A: &[u8] = b"contenu du mod A";
pub(super) const B: &[u8] = b"contenu du mod B";

pub(super) fn sha512(b: &[u8]) -> String {
    hex::encode(Sha512::digest(b))
}

pub(super) fn build_zip(dir: &Path, entries: &[(&str, &[u8])]) -> std::path::PathBuf {
    let p = dir.join("pack.mrpack");
    let mut w = zip::ZipWriter::new(File::create(&p).unwrap());
    for (n, c) in entries {
        w.start_file(*n, SimpleFileOptions::default()).unwrap();
        w.write_all(c).unwrap();
    }
    w.finish().unwrap();
    p
}

pub(super) fn file_json(path: &str, url: &str, content: &[u8]) -> serde_json::Value {
    serde_json::json!({
        "path": path, "hashes": {"sha512": sha512(content)}, "downloads": [url], "fileSize": content.len()
    })
}

pub(super) fn index_json(deps: serde_json::Value, files: Vec<serde_json::Value>) -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!({
            "formatVersion": 1, "game": "minecraft", "versionId": "1.0.0", "name": "Mon Pack", "files": files, "dependencies": deps
        }))
        .unwrap()
}

pub(super) struct Env {
    tmp: tempfile::TempDir,
    instances: InstanceStore,
    store: std::path::PathBuf,
    idx: StoreIndex,
    server: MockServer,
}

pub(super) async fn env() -> Env {
    let tmp = tempfile::tempdir().unwrap();
    let store = tmp.path().join("store");
    std::fs::create_dir_all(&store).unwrap();
    let idx = StoreIndex::open(store.join("index.db")).unwrap();
    let server = MockServer::start().await;
    for (p, c) in [("/a.jar", A), ("/b.jar", B)] {
        Mock::given(method("GET"))
            .and(path(p))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(c.to_vec()))
            .mount(&server)
            .await;
    }
    let instances = InstanceStore::new(tmp.path().join("instances"));
    Env { tmp, instances, store, idx, server }
}

pub(super) fn opts() -> ImportOptions {
    ImportOptions {
        allowed_hosts: vec!["127.0.0.1".into()],
        allow_http: true,
        dl: DlOptions { retry_delay: std::time::Duration::from_millis(5), attempts: 1, ..Default::default() },
        ..Default::default()
    }
}

pub(super) async fn run(e: &Env, pack: &Path, o: &ImportOptions) -> Result<Instance> {
    import(pack, &e.instances, &e.store, &e.idx, o, None, Arc::new(AtomicBool::new(false))).await
}

pub(super) fn std_files(e: &Env) -> Vec<serde_json::Value> {
    vec![
        file_json("mods/a.jar", &format!("{}/a.jar", e.server.uri()), A),
        file_json("mods/b.jar", &format!("{}/b.jar", e.server.uri()), B),
    ]
}

pub(super) fn cf_manifest(files: serde_json::Value) -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!({
        "minecraft": {"version": "1.20.1", "modLoaders": [{"id": "forge-47.2.0", "primary": true}]},
        "manifestType": "minecraftModpack", "name": "CF Pack", "overrides": "overrides", "files": files
    }))
    .unwrap()
}

pub(super) async fn cf_redirect(e: &Env, project: u64, file: u64, cdn_path: &str) {
    Mock::given(method("GET"))
        .and(path(format!("/api/v1/mods/{project}/files/{file}/download")))
        .respond_with(
            ResponseTemplate::new(307).insert_header("Location", format!("{}{cdn_path}", e.server.uri()).as_str()),
        )
        .mount(&e.server)
        .await;
}

pub(super) async fn run_cf(e: &Env, pack: &Path) -> Result<CfImportResult> {
    let cf = CfResolver::with_base_url(e.server.uri());
    import_curseforge(pack, &cf, &e.instances, &e.store, &e.idx, &opts(), None, Arc::new(AtomicBool::new(false))).await
}

mod curseforge;
mod modrinth;
mod plain;
mod provenance;
