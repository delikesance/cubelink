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
pub(super) const C1: &[u8] = b"mod c ajoute";
pub(super) const D1: &[u8] = b"mod d retire";
pub(super) const CFG1: &[u8] = b"volume=1\n";
pub(super) const CFG2: &[u8] = b"volume=2\n";

pub(super) fn sha512(b: &[u8]) -> String {
    hex::encode(Sha512::digest(b))
}

pub(super) struct Env {
    pub(super) tmp: tempfile::TempDir,
    pub(super) instances: InstanceStore,
    pub(super) store: PathBuf,
    pub(super) idx: StoreIndex,
    pub(super) server: MockServer,
}

pub(super) async fn env() -> Env {
    let tmp = tempfile::tempdir().unwrap();
    let store = tmp.path().join("store");
    std::fs::create_dir_all(&store).unwrap();
    let idx = StoreIndex::open(store.join("index.db")).unwrap();
    let server = MockServer::start().await;
    for c in [A1, A2, B1, C1, D1] {
        Mock::given(method("GET"))
            .and(path(format!("/{}", &sha512(c)[..16])))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(c.to_vec()))
            .mount(&server)
            .await;
    }
    Env { instances: InstanceStore::new(tmp.path().join("instances")), tmp, store, idx, server }
}

pub(super) fn opts() -> ImportOptions {
    ImportOptions {
        allowed_hosts: vec!["127.0.0.1".into()],
        allow_http: true,
        dl: DlOptions { retry_delay: std::time::Duration::from_millis(5), attempts: 1, ..Default::default() },
        ..Default::default()
    }
}

/// `.mrpack` : `files` = (chemin, contenu servi par le faux serveur), `overrides` = (chemin dans le zip, contenu).
pub(super) fn pack(
    e: &Env,
    name: &str,
    version: &str,
    loader_version: &str,
    files: &[(&str, &[u8])],
    overrides: &[(&str, &[u8])],
) -> PathBuf {
    let files: Vec<serde_json::Value> = files
        .iter()
        .map(|(p, c)| {
            serde_json::json!({"path": p, "hashes": {"sha512": sha512(c), "sha1": crate::unknown_mods::sha1_hex(c)},
                "downloads": [format!("{}/{}", e.server.uri(), &sha512(c)[..16])], "fileSize": c.len()})
        })
        .collect();
    let index = serde_json::to_vec(&serde_json::json!({
        "formatVersion": 1, "game": "minecraft", "versionId": version, "name": "Mon Pack", "files": files,
        "dependencies": {"minecraft": "1.21.1", "fabric-loader": loader_version}
    }))
    .unwrap();
    let p = e.tmp.path().join(format!("{name}.mrpack"));
    let mut w = zip::ZipWriter::new(std::fs::File::create(&p).unwrap());
    w.start_file("modrinth.index.json", SimpleFileOptions::default()).unwrap();
    w.write_all(&index).unwrap();
    for (n, c) in overrides {
        w.start_file(*n, SimpleFileOptions::default()).unwrap();
        w.write_all(c).unwrap();
    }
    w.finish().unwrap();
    p
}

pub(super) fn origin(v: &str) -> PackOrigin {
    PackOrigin { source: "modrinth".into(), project_id: "PROJ".into(), version_id: v.into() }
}

/// Installe `v1` comme le fait « Parcourir » : import, puis origine enregistrée.
pub(super) async fn install(e: &Env, v1: &Path) -> (Instance, PathBuf) {
    let inst = mrpack::import(v1, &e.instances, &e.store, &e.idx, &opts(), None, Arc::new(AtomicBool::new(false)))
        .await
        .unwrap();
    let inst = e.instances.set_pack(&inst.id, Some(origin("v1"))).unwrap();
    let g = e.instances.game_dir(&inst.id).unwrap();
    (inst, g)
}

pub(super) async fn update(e: &Env, id: &str, v1: &Path, v2: &Path) -> Result<ModpackUpdateResult> {
    apply(
        &e.instances,
        id,
        Some(v1),
        v2,
        origin("v2"),
        &CfResolver::new(),
        &e.store,
        &e.idx,
        &opts(),
        None,
        Arc::new(AtomicBool::new(false)),
    )
    .await
}

/// Photographie du dossier de jeu : chemin -> contenu, sans le dossier de sauvegarde.
pub(super) fn snapshot(g: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        for en in std::fs::read_dir(dir).unwrap().flatten() {
            let p = en.path();
            let rel = p.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
            if rel == BACKUP_DIR {
                continue;
            }
            if p.is_dir() {
                walk(root, &p, out);
            } else {
                out.insert(rel, std::fs::read(&p).unwrap());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(g, g, &mut out);
    out
}

pub(super) fn refs(e: &Env) -> BTreeMap<String, u32> {
    e.idx.all().unwrap().into_iter().map(|x| (x.sha256, x.refs)).collect()
}

/// v1 : a1, b, d + config ; v2 : a2 (remplace a1), b (inchangé), c (ajouté), d retiré + config changée.
pub(super) fn v1v2(e: &Env) -> (PathBuf, PathBuf) {
    let v1 = pack(
        e,
        "v1",
        "v1",
        "0.16.5",
        &[("mods/a.jar", A1), ("mods/b.jar", B1), ("mods/d.jar", D1)],
        &[("overrides/config/x.toml", CFG1), ("overrides/config/y.toml", b"y=1")],
    );
    let v2 = pack(
        e,
        "v2",
        "v2",
        "0.16.5",
        &[("mods/a.jar", A2), ("mods/b.jar", B1), ("mods/c.jar", C1)],
        &[("overrides/config/x.toml", CFG2), ("overrides/config/y.toml", b"y=1")],
    );
    (v1, v2)
}

pub(super) fn providers(mr: &MockServer) -> Providers {
    Providers {
        modrinth: ModrinthClient::with_base_url(format!("{}/v2", mr.uri()), "test"),
        cf: CfApi::with_base("http://127.0.0.1:1", ""),
        allow_loopback: true,
    }
}

pub(super) fn installed_inst(version: &str, source: &str) -> Instance {
    Instance {
        id: "i1".into(),
        name: "Mon Pack".into(),
        minecraft: "1.21.1".into(),
        loader: LoaderSpec { loader: Loader::Fabric, version: "0.16.5".into() },
        ram_mb: 0,
        mod_count: 0,
        java_path: None,
        jvm_args: String::new(),
        wrapper: String::new(),
        art: None,
        pack: Some(PackOrigin { source: source.into(), project_id: "PROJ".into(), version_id: version.into() }),
    }
}

pub(super) fn ver(id: &str, number: &str, date: &str, kind: &str) -> serde_json::Value {
    serde_json::json!({"id": id, "project_id": "PROJ", "name": format!("Pack {number}"), "version_number": number, "date_published": date,
        "version_type": kind, "game_versions": ["1.21.1"], "loaders": ["fabric"],
        "files": [{"url": "https://cdn.modrinth.com/data/PROJ/versions/x/p.mrpack", "filename": "p.mrpack", "primary": true, "size": 1, "hashes": {"sha1": "a", "sha512": "b"}}]})
}

pub(super) async fn serve_versions(mr: &MockServer, list: Vec<serde_json::Value>) {
    Mock::given(method("GET"))
        .and(path("/v2/project/PROJ/version"))
        .respond_with(ResponseTemplate::new(200).set_body_json(list))
        .mount(mr)
        .await;
}

mod check;
mod failure;
mod guards;
mod protected;
mod provenance;
mod update;

#[path = "tests_dup.rs"]
mod dup;
