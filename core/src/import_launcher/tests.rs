use super::*;
use crate::instance::InstanceStore;
use crate::mrpack::FilesProgress;
use crate::store::index::{object_rel_path, StoreIndex};
use crate::store::link::same_file;
use crate::types::{Error, Instance, Loader, LoaderSpec, Result};
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

pub(super) fn w(p: &Path, content: &[u8]) {
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, content).unwrap();
}

pub(super) fn mmc_pack(comps: &[(&str, &str)]) -> String {
    let c: Vec<Value> = comps.iter().map(|(u, v)| serde_json::json!({"uid": u, "version": v})).collect();
    serde_json::json!({"formatVersion": 1, "components": c}).to_string()
}

pub(super) fn prism(instances: &Path, dir: &str, name: &str, comps: &[(&str, &str)]) -> PathBuf {
    let d = instances.join(dir);
    w(&d.join("instance.cfg"), format!("[General]\r\nInstanceType=OneSix\r\nname={name}\r\n").as_bytes());
    w(&d.join("mmc-pack.json"), mmc_pack(comps).as_bytes());
    d
}

pub(super) fn cf(instances: &Path, dir: &str, name: &str, mc: &str, loader: Option<&str>) -> PathBuf {
    let d = instances.join(dir);
    let base = loader.map(|l| serde_json::json!({"name": l, "minecraftVersion": mc}));
    w(
        &d.join("minecraftinstance.json"),
        serde_json::json!({"name": name, "gameVersion": mc, "baseModLoader": base}).to_string().as_bytes(),
    );
    d
}

pub(super) fn modrinth_db(root: &Path, rows: &[(&str, &str, &str, &str, Option<&str>)]) {
    fs::create_dir_all(root).unwrap();
    let c = rusqlite::Connection::open(root.join("app.db")).unwrap();
    c.execute_batch("CREATE TABLE profiles (path TEXT PRIMARY KEY, name TEXT, icon_path TEXT, game_version TEXT, mod_loader TEXT, mod_loader_version TEXT, created INTEGER)").unwrap();
    for (path, name, mc, loader, ver) in rows {
        c.execute("INSERT INTO profiles (path, name, game_version, mod_loader, mod_loader_version, created) VALUES (?1, ?2, ?3, ?4, ?5, 0)", rusqlite::params![path, name, mc, loader, ver]).unwrap();
        fs::create_dir_all(root.join("profiles").join(path)).unwrap();
    }
}

pub(super) fn lone(l: Loader, v: &str) -> LoaderSpec {
    LoaderSpec { loader: l, version: v.into() }
}

pub(super) struct Env {
    _t: tempfile::TempDir,
    src: PathBuf,
    store: PathBuf,
    index: StoreIndex,
    instances: InstanceStore,
}

/// Une instance Prism Fabric avec mods, configs, monde, options, pack de ressources et shader.
pub(super) fn env() -> Env {
    let t = tempfile::tempdir().unwrap();
    let store = t.path().join("store");
    fs::create_dir_all(&store).unwrap();
    let index = StoreIndex::open(t.path().join("index.db")).unwrap();
    let instances = InstanceStore::new(t.path().join("instances"));
    let src = prism(
        &t.path().join("prism/instances"),
        "pack",
        "Mon Pack",
        &[("net.minecraft", "1.21.1"), ("net.fabricmc.fabric-loader", "0.16.5")],
    );
    let g = src.join("minecraft");
    w(&g.join("mods/sodium.jar"), b"jar sodium");
    w(&g.join("mods/lithium.jar.disabled"), b"jar lithium");
    w(&g.join("mods/sub/dossier.jar"), b"jar dans un sous-dossier");
    w(&g.join("mods/dup.jar"), b"jar sodium");
    w(&g.join("mods/tool.exe"), b"MZ");
    w(&g.join("config/sodium.json"), b"{\"a\":1}");
    w(&g.join("saves/Monde/level.dat"), b"niveau");
    w(&g.join("saves/Monde/region/r.0.0.mca"), b"region");
    w(&g.join("saves/Monde/session.lock"), b"lock");
    w(&g.join("options.txt"), b"fov:70");
    w(&g.join("servers.dat"), b"srv");
    w(&g.join("resourcepacks/pack.zip"), b"zip pack");
    w(&g.join("shaderpacks/bsl.zip"), b"zip shader");
    w(&g.join("shaderpacks/bsl.zip.txt"), b"options=1");
    w(&g.join("logs/latest.log"), b"ne pas importer");
    w(&g.join("crash-reports/c.txt"), b"ne pas importer");
    w(&g.join(".fabric/x"), b"ne pas importer");
    w(&g.join("versions/x.jar"), b"ne pas importer");
    Env { _t: t, src, store, index, instances }
}

pub(super) fn snapshot(dir: &Path) -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in fs::read_dir(&d).unwrap().flatten() {
            let p = e.path();
            if e.file_type().unwrap().is_dir() {
                stack.push(p);
            } else {
                out.push((p.strip_prefix(dir).unwrap().display().to_string(), fs::read(&p).unwrap()));
            }
        }
    }
    out.sort();
    out
}

pub(super) fn run(e: &Env, params: &ImportParams) -> Result<Instance> {
    let det = load_instance(&e.src, Launcher::Prism).unwrap();
    import_instance(&det, params, &e.instances, &e.store, &e.index, None, Arc::new(AtomicBool::new(false)))
}

mod import;
mod readers;
mod scan;
