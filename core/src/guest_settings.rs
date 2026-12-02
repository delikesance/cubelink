//! Réglages personnels de l'invité (touches, options vidéo et audio, shaders) repris d'une instance invitée à l'autre.
//!
//! Chaque « Rejoindre » crée une instance invitée neuve (dossier vide, voir `guest`) : sans reprise, le joueur
//! retrouvait les options par défaut de Minecraft à chaque fois. On copie ses fichiers d'options depuis la
//! dernière instance invitée du même modpack (même version de Minecraft), en préférant celle du même ami.
//! Rien n'est écrasé : un fichier déjà présent dans la nouvelle instance est gardé.
use std::path::Path;
use std::time::SystemTime;

use crate::guest::{read_meta, sanitize_name};
use crate::instance::{InstanceKind, InstanceStore};
use crate::types::{Manifest, Result};

/// Fichiers propres au joueur : options de Minecraft (touches comprises), OptiFine et shaders.
pub const PERSONAL_FILES: &[&str] = &["options.txt", "optionsof.txt", "optionsshaders.txt"];

/// Copie les réglages personnels de la dernière instance invitée comparable vers `new_id`.
/// Rend l'id de l'instance source, `None` s'il n'y en a aucune.
pub fn carry_personal_settings(
    store: &InstanceStore,
    new_id: &str,
    host_key: &str,
    manifest: &Manifest,
) -> Result<Option<String>> {
    let Some(src_id) = previous_guest(store, new_id, host_key, manifest) else { return Ok(None) };
    let (src, dst) = (store.game_dir(&src_id)?, store.game_dir(new_id)?);
    std::fs::create_dir_all(&dst)?;
    for name in PERSONAL_FILES {
        let (from, to) = (src.join(name), dst.join(name));
        if from.is_file() && !to.exists() {
            std::fs::copy(&from, &to)?;
        }
    }
    Ok(Some(src_id))
}

/// Instance invitée la plus pertinente : même modpack et même Minecraft, avec un `options.txt` ; le même ami d'abord,
/// puis les options modifiées le plus récemment.
fn previous_guest(store: &InstanceStore, new_id: &str, host_key: &str, manifest: &Manifest) -> Option<String> {
    let pack_prefix = sanitize_name(&manifest.name).to_lowercase();
    store
        .list()
        .into_iter()
        .filter(|i| i.id != new_id && i.minecraft == manifest.minecraft)
        .filter(|i| store.kind(&i.id).ok() == Some(InstanceKind::Guest))
        .filter_map(|i| {
            let meta = read_meta(store, &i.id).ok()?;
            let same_pack = if meta.pack.is_empty() {
                i.name.to_lowercase().starts_with(&pack_prefix)
            } else {
                meta.pack == manifest.name
            };
            let options = store.game_dir(&i.id).ok()?.join("options.txt");
            let changed = modified(&options)?;
            let same_host = !host_key.is_empty() && meta.host_key == host_key;
            same_pack.then_some(((same_host, changed), i.id))
        })
        .max_by(|a, b| a.0.cmp(&b.0))
        .map(|(_, id)| id)
}

fn modified(p: &Path) -> Option<SystemTime> {
    std::fs::metadata(p).ok().filter(|m| m.is_file())?.modified().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::guest::create_guest_instance_from_host;
    use crate::store::index::StoreIndex;
    use crate::types::{Loader, LoaderSpec};
    use std::fs;

    struct Env {
        store: InstanceStore,
        index: StoreIndex,
        root: std::path::PathBuf,
        _t: tempfile::TempDir,
    }

    fn env() -> Env {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().join("cache");
        fs::create_dir_all(&root).unwrap();
        let index = StoreIndex::open(t.path().join("index.db")).unwrap();
        Env { store: InstanceStore::new(t.path().join("instances")), index, root, _t: t }
    }

    fn pack(name: &str, mc: &str) -> Manifest {
        Manifest {
            name: name.into(),
            minecraft: mc.into(),
            loader: LoaderSpec { loader: Loader::NeoForge, version: "21.1.77".into() },
            java_major: 21,
            files: vec![],
        }
    }

    fn guest(e: &Env, m: &Manifest, host: &str, options: Option<&str>) -> String {
        let g = create_guest_instance_from_host(&e.store, m, "Ami", host, &e.root, &e.index).unwrap();
        if let Some(o) = options {
            let gd = e.store.game_dir(&g.id).unwrap();
            fs::create_dir_all(&gd).unwrap();
            fs::write(gd.join("options.txt"), o).unwrap();
            fs::write(gd.join("optionsshaders.txt"), format!("shader de {o}")).unwrap();
        }
        g.id
    }

    fn options_of(e: &Env, id: &str) -> Option<String> {
        fs::read_to_string(e.store.game_dir(id).unwrap().join("options.txt")).ok()
    }

    #[test]
    fn rejoindre_reprend_les_touches_et_options_de_la_derniere_instance() {
        let e = env();
        let m = pack("ATM10 Sky", "1.21.1");
        let old = guest(&e, &m, "aa", Some("key_key.jump:key.keyboard.v"));
        let new = guest(&e, &m, "aa", None);
        assert_eq!(carry_personal_settings(&e.store, &new, "aa", &m).unwrap(), Some(old));
        assert_eq!(options_of(&e, &new).as_deref(), Some("key_key.jump:key.keyboard.v"));
        let shaders = fs::read_to_string(e.store.game_dir(&new).unwrap().join("optionsshaders.txt")).unwrap();
        assert_eq!(shaders, "shader de key_key.jump:key.keyboard.v");
    }

    #[test]
    fn le_meme_ami_passe_avant_une_instance_plus_recente_d_un_autre() {
        let e = env();
        let m = pack("ATM10 Sky", "1.21.1");
        let mine = guest(&e, &m, "aa", Some("fov:90"));
        std::thread::sleep(std::time::Duration::from_millis(20));
        let _other = guest(&e, &m, "bb", Some("fov:30"));
        let new = guest(&e, &m, "aa", None);
        assert_eq!(carry_personal_settings(&e.store, &new, "aa", &m).unwrap(), Some(mine));
        assert_eq!(options_of(&e, &new).as_deref(), Some("fov:90"));
    }

    #[test]
    fn autre_pack_ou_autre_version_de_minecraft_ne_sont_pas_repris() {
        let e = env();
        let m = pack("ATM10 Sky", "1.21.1");
        guest(&e, &pack("Create Aero", "1.21.1"), "aa", Some("fov:10"));
        guest(&e, &pack("ATM10 Sky", "1.20.1"), "aa", Some("fov:20"));
        let new = guest(&e, &m, "aa", None);
        assert_eq!(carry_personal_settings(&e.store, &new, "aa", &m).unwrap(), None);
        assert_eq!(options_of(&e, &new), None);
    }

    #[test]
    fn une_option_deja_presente_n_est_jamais_ecrasee() {
        let e = env();
        let m = pack("ATM10 Sky", "1.21.1");
        guest(&e, &m, "aa", Some("fov:90"));
        let new = guest(&e, &m, "aa", None);
        fs::write(e.store.game_dir(&new).unwrap().join("options.txt"), "fov:70").unwrap();
        carry_personal_settings(&e.store, &new, "aa", &m).unwrap();
        assert_eq!(options_of(&e, &new).as_deref(), Some("fov:70"));
    }

    #[test]
    fn une_instance_qui_n_est_pas_invitee_n_est_pas_une_source() {
        let e = env();
        let m = pack("ATM10 Sky", "1.21.1");
        let own = e.store.create("ATM10 Sky (invité) 9", "1.21.1", m.loader.clone(), 4096).unwrap();
        let gd = e.store.game_dir(&own.id).unwrap();
        fs::create_dir_all(&gd).unwrap();
        fs::write(gd.join("options.txt"), "fov:1").unwrap();
        let new = guest(&e, &m, "aa", None);
        assert_eq!(carry_personal_settings(&e.store, &new, "aa", &m).unwrap(), None);
    }
}
