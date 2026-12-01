//! Tests de la mise à jour d'un modpack CurseForge : détection, application, garde anti-doublon, refus.

use super::*;
use std::io::Write;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};
use zip::write::SimpleFileOptions;

use crate::browse::Providers;
use crate::providers::curseforge_api::CfApi;
use crate::providers::modrinth_api::ModrinthClient;

pub(super) const A1: &[u8] = b"mod a version 1";
pub(super) const A2: &[u8] = b"mod a version 2";
pub(super) const B1: &[u8] = b"mod b";
pub(super) const D1: &[u8] = b"mod d retire";
pub(super) const X1: &[u8] = b"mod x sans empreinte";
pub(super) const CFG1: &[u8] = b"volume=1\n";
pub(super) const CFG2: &[u8] = b"volume=2\n";
pub(super) const PROJECT: &str = "100";

pub(super) struct Env {
    tmp: tempfile::TempDir,
    instances: InstanceStore,
    store: PathBuf,
    idx: StoreIndex,
    server: MockServer,
}

pub(super) async fn env() -> Env {
    let tmp = tempfile::tempdir().unwrap();
    let store = tmp.path().join("store");
    std::fs::create_dir_all(&store).unwrap();
    let idx = StoreIndex::open(store.join("index.db")).unwrap();
    Env {
        instances: InstanceStore::new(tmp.path().join("instances")),
        tmp,
        store,
        idx,
        server: MockServer::start().await,
    }
}

pub(super) fn opts() -> ImportOptions {
    ImportOptions {
        allowed_hosts: vec!["127.0.0.1".into()],
        allow_http: true,
        dl: DlOptions { retry_delay: std::time::Duration::from_millis(5), attempts: 1, ..Default::default() },
        ..Default::default()
    }
}

pub(super) fn resolver(e: &Env) -> CfResolver {
    CfResolver::with_base_url(e.server.uri()).with_api(e.server.uri(), "k")
}

pub(super) fn origin(v: &str) -> PackOrigin {
    PackOrigin { source: "curseforge".into(), project_id: PROJECT.into(), version_id: v.into() }
}

/// Fichier de mod CurseForge tel que l'API le décrit.
pub(super) struct CfMod {
    id: u64,
    name: &'static str,
    content: &'static [u8],
    /// `false` : pas d'URL de distribution (mod non redistribuable).
    has_url: bool,
    /// `false` : l'API ne donne pas de SHA-1.
    has_sha1: bool,
    /// Projet CurseForge (deux fichiers du même projet = deux versions du même mod).
    project: u64,
}

pub(super) fn cf_mod(id: u64, name: &'static str, content: &'static [u8]) -> CfMod {
    CfMod { id, name, content, has_url: true, has_sha1: true, project: 500 + id }
}

/// Sert l'API de résolution groupée et le CDN pour `mods`.
pub(super) async fn mount_mods(e: &Env, mods: &[&CfMod]) {
    let data: Vec<serde_json::Value> = mods
        .iter()
        .map(|m| {
            let url = m.has_url.then(|| format!("{}/files/{}/{}", e.server.uri(), m.id, m.name));
            let hashes = if m.has_sha1 { vec![serde_json::json!({"value": crate::unknown_mods::sha1_hex(m.content), "algo": 1})] } else { vec![] };
            serde_json::json!({"id": m.id, "fileName": m.name, "downloadUrl": url, "fileLength": m.content.len(), "hashes": hashes})
        })
        .collect();
    Mock::given(method("POST"))
        .and(path("/v1/mods/files"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({ "data": data })))
        .mount(&e.server)
        .await;
    for m in mods.iter().filter(|m| m.has_url) {
        Mock::given(method("GET"))
            .and(path(format!("/files/{}/{}", m.id, m.name)))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(m.content.to_vec()))
            .mount(&e.server)
            .await;
    }
}

/// Zip CurseForge : `manifest.json` (Minecraft `mc`, Fabric 0.16.5) et overrides.
pub(super) fn cf_zip(e: &Env, name: &str, mc: &str, mods: &[&CfMod], overrides: &[(&str, &[u8])]) -> PathBuf {
    let files: Vec<serde_json::Value> =
        mods.iter().map(|m| serde_json::json!({"projectID": m.project, "fileID": m.id, "required": true})).collect();
    let manifest = serde_json::to_vec(&serde_json::json!({
        "minecraft": {"version": mc, "modLoaders": [{"id": "fabric-0.16.5", "primary": true}]},
        "manifestType": "minecraftModpack", "name": "CF Pack", "overrides": "overrides", "files": files
    }))
    .unwrap();
    let p = e.tmp.path().join(format!("{name}.zip"));
    let mut w = zip::ZipWriter::new(std::fs::File::create(&p).unwrap());
    w.start_file("manifest.json", SimpleFileOptions::default()).unwrap();
    w.write_all(&manifest).unwrap();
    for (n, c) in overrides {
        w.start_file(*n, SimpleFileOptions::default()).unwrap();
        w.write_all(c).unwrap();
    }
    w.finish().unwrap();
    p
}

/// Installe `v1` comme « Parcourir » : import CurseForge, puis origine enregistrée.
pub(super) async fn install(e: &Env, v1: &Path) -> (Instance, PathBuf) {
    let r = mrpack::import_curseforge(
        v1,
        &resolver(e),
        &e.instances,
        &e.store,
        &e.idx,
        &opts(),
        None,
        Arc::new(AtomicBool::new(false)),
    )
    .await
    .unwrap();
    let inst = e.instances.set_pack(&r.instance.id, Some(origin("1"))).unwrap();
    let g = e.instances.game_dir(&inst.id).unwrap();
    (inst, g)
}

pub(super) async fn update_with(
    e: &Env,
    cf: &CfResolver,
    id: &str,
    old: Option<&Path>,
    new: &Path,
) -> Result<ModpackUpdateResult> {
    apply(
        &e.instances,
        id,
        old,
        new,
        origin("2"),
        cf,
        &e.store,
        &e.idx,
        &opts(),
        None,
        Arc::new(AtomicBool::new(false)),
    )
    .await
}

pub(super) async fn update(e: &Env, id: &str, v1: &Path, v2: &Path) -> Result<ModpackUpdateResult> {
    update_with(e, &resolver(e), id, Some(v1), v2).await
}

pub(super) fn err_text(r: Result<ModpackUpdateResult>) -> String {
    r.expect_err("la mise à jour aurait dû être refusée").to_string()
}

// ---------- Application ----------

pub(super) fn cf_file(id: u64, date: &str, release_type: u32, server_pack: bool, mc: &str) -> serde_json::Value {
    serde_json::json!({"id": id, "modId": 100, "displayName": format!("Pack {id}"), "fileName": format!("pack-{id}.zip"), "fileDate": date,
        "downloadUrl": format!("https://edge.forgecdn.net/files/0/{id}/pack-{id}.zip"), "releaseType": release_type,
        "isServerPack": server_pack, "gameVersions": [mc, "Fabric"]})
}

pub(super) async fn mount_files(s: &MockServer, files: Vec<serde_json::Value>) {
    for f in &files {
        Mock::given(method("GET"))
            .and(path(format!("/v1/mods/100/files/{}", f["id"])))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({ "data": f })))
            .mount(s)
            .await;
    }
    Mock::given(method("GET"))
        .and(path("/v1/mods/100/files"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({ "data": files })))
        .mount(s)
        .await;
}

pub(super) fn cf_providers(s: &MockServer, key: &str) -> Providers {
    Providers {
        modrinth: ModrinthClient::with_base_url("http://127.0.0.1:1/v2", "test"),
        cf: CfApi::with_base(s.uri(), key),
        allow_loopback: true,
    }
}

pub(super) fn installed(file_id: &str) -> Instance {
    Instance {
        id: "i1".into(),
        name: "CF Pack".into(),
        minecraft: "1.21.1".into(),
        loader: LoaderSpec { loader: Loader::Fabric, version: "0.16.5".into() },
        ram_mb: 0,
        mod_count: 0,
        java_path: None,
        jvm_args: String::new(),
        wrapper: String::new(),
        art: None,
        pack: Some(origin(file_id)),
    }
}

mod check;
mod recorded;
mod unresolved;
mod update;
