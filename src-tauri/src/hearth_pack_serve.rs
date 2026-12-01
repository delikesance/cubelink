//! Modpack d'un serveur de groupe servi aux autres membres (« Installer le modpack »), même sans partie en cours :
//! manifeste calculé à la demande (canal de manifeste, requête `G`), fichiers par le transfert de « Rejoindre ».
//!
//! Seuls les membres du groupe (hors moi) y ont droit, et seulement si l'instance liée ici a encore le modpack épinglé
//! par le groupe. Un modpack servi est oublié après [`IDLE`] sans demande, ou dès qu'un de ses fichiers change.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use core_lib::instance::InstanceStore;
use core_lib::manifest::{build_manifest, pack_pin_hash, ManifestOptions};
use core_lib::types::Manifest;
use p2p_lib::hearth::model::GroupId;
use p2p_lib::manifest_channel::{GroupPackFuture, GroupPackSource};
use p2p_lib::reach::Reach;
use p2p_lib::transfer::send::{Host, PeerAuthorizer, ServeIndex, ServeLimits};

use crate::hearth::{parse_key, HearthRuntime};
use p2p_lib::presence::PeerKey;
use crate::state::lock;

/// Durée pendant laquelle un modpack servi reste prêt sans nouvelle demande de manifeste.
pub const IDLE: Duration = Duration::from_secs(2 * 3600);
/// Après un refus (instance sans le modpack du groupe), délai avant de hacher de nouveau l'instance.
const REFUSAL: Duration = Duration::from_secs(30);

/// Ce que le service doit savoir d'un groupe (fourni par `HearthRuntime`, simulé dans les tests).
pub trait GroupView: Send + Sync {
    fn me(&self) -> PeerKey;
    /// Membres du groupe ; `None` : groupe inconnu ici.
    fn members(&self, g: &GroupId) -> Option<Vec<PeerKey>>;
    /// Nom du groupe, empreinte du modpack épinglé et instance liée sur ce PC.
    fn pack(&self, g: &GroupId) -> Option<GroupPack>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupPack {
    pub name: String,
    pub pin: String,
    pub instance: Option<String>,
}

/// Hearth coupé sur ce PC : aucun groupe n'existe pour le service (rien n'est servi).
impl GroupView for HearthRuntime {
    fn me(&self) -> PeerKey {
        HearthRuntime::me(self)
    }
    fn members(&self, g: &GroupId) -> Option<Vec<PeerKey>> {
        self.enabled().then(|| self.state(g)).flatten().map(|s| s.members.iter().copied().collect())
    }
    fn pack(&self, g: &GroupId) -> Option<GroupPack> {
        let s = self.enabled().then(|| self.state(g)).flatten()?;
        Some(GroupPack { name: s.name, pin: s.pack.manifest_hash, instance: self.instance_of(g) })
    }
}

/// Un autre membre du groupe `g` (clé hexadécimale).
fn is_member(view: &dyn GroupView, g: &GroupId, peer: &str) -> bool {
    let Some(k) = parse_key(peer) else { return false };
    k != view.me() && view.members(g).is_some_and(|m| m.contains(&k))
}

/// Accès aux fichiers du modpack d'un groupe : ses membres seulement, relus à chaque requête (un membre retiré perd
/// l'accès aussitôt).
struct MemberAuthz {
    view: Arc<dyn GroupView>,
    group: GroupId,
}

impl PeerAuthorizer for MemberAuthz {
    fn is_allowed(&self, public_key: &str) -> bool {
        is_member(self.view.as_ref(), &self.group, public_key)
    }
    fn denial(&self, _public_key: &str) -> Reach {
        Reach::NotInvited
    }
}

struct Entry {
    host: Arc<Host>,
    manifest: Manifest,
    pin: String,
    instance: String,
    used: Instant,
}

/// Modpacks des groupes servis par ce PC.
pub struct GroupPacks {
    view: Arc<dyn GroupView>,
    instances: Arc<InstanceStore>,
    snap_root: PathBuf,
    entries: Mutex<HashMap<GroupId, Entry>>,
    /// Derniers refus : (empreinte du groupe, instance, heure). Un membre qui réessaie ne fait pas tout rehacher.
    refused: Mutex<HashMap<GroupId, (String, String, Instant)>>,
    /// Un seul calcul de manifeste à la fois (hachage de tous les fichiers de l'instance).
    building: tokio::sync::Mutex<()>,
}

impl GroupPacks {
    pub fn new(view: Arc<dyn GroupView>, instances: Arc<InstanceStore>, snap_root: PathBuf) -> Arc<Self> {
        Arc::new(Self {
            view,
            instances,
            snap_root,
            entries: Mutex::default(),
            refused: Mutex::default(),
            building: tokio::sync::Mutex::new(()),
        })
    }

    /// Hôtes des modpacks servis en ce moment (les modpacks inactifs depuis [`IDLE`] sont oubliés).
    pub fn hosts(&self) -> Vec<Arc<Host>> {
        let mut e = lock(&self.entries);
        let expired: Vec<GroupId> = e.iter().filter(|(_, x)| x.used.elapsed() >= IDLE).map(|(g, _)| *g).collect();
        for g in expired {
            e.remove(&g);
            // Copies des configs servies : inutiles une fois le modpack oublié.
            let _ = std::fs::remove_dir_all(self.snap_dir(&g));
        }
        e.values().map(|x| x.host.clone()).collect()
    }

    fn snap_dir(&self, g: &GroupId) -> PathBuf {
        self.snap_root.join(format!("hearth-{}", g.to_hex()))
    }

    fn cached(&self, g: &GroupId, pin: &str, instance: &str) -> Option<Manifest> {
        let mut e = lock(&self.entries);
        let x = e.get_mut(g).filter(|x| x.pin == pin && x.instance == instance && x.used.elapsed() < IDLE)?;
        x.used = Instant::now();
        Some(x.manifest.clone())
    }

    /// Manifeste du modpack du groupe `g` pour le membre `peer` ; prépare au passage le service de ses fichiers.
    pub async fn manifest_for(self: &Arc<Self>, peer: &str, g: GroupId) -> Result<Manifest, Reach> {
        if !is_member(self.view.as_ref(), &g, peer) {
            return Err(Reach::NotInvited);
        }
        let pack = self.view.pack(&g).ok_or(Reach::NotInvited)?;
        let instance = pack.instance.clone().ok_or(Reach::NothingShared)?;
        let _one = self.building.lock().await;
        if let Some(m) = self.cached(&g, &pack.pin, &instance) {
            return Ok(m);
        }
        let recent = lock(&self.refused).get(&g).is_some_and(|(p, i, at)| *p == pack.pin && *i == instance && at.elapsed() < REFUSAL);
        if recent {
            return Err(Reach::NothingShared);
        }
        let (store, snap) = (self.instances.clone(), self.snap_dir(&g));
        let (p2, i2) = (pack.clone(), instance.clone());
        let built = tokio::task::spawn_blocking(move || build_group_manifest(&store, &i2, &snap, &p2))
            .await
            .map_err(|_| Reach::NothingShared)
            .and_then(|r| r);
        let (manifest, index) = match built {
            Ok(v) => v,
            Err(r) => {
                lock(&self.refused).insert(g, (pack.pin.clone(), instance, Instant::now()));
                return Err(r);
            }
        };
        lock(&self.refused).remove(&g);
        let host = Host::new(index, Arc::new(MemberAuthz { view: self.view.clone(), group: g }), ServeLimits::default());
        let weak = Arc::downgrade(self);
        // Un fichier a changé depuis le manifeste : le prochain membre qui demande obtient un manifeste recalculé.
        host.set_on_drift(Arc::new(move || {
            if let Some(p) = weak.upgrade() {
                lock(&p.entries).remove(&g);
            }
        }));
        let entry = Entry { host, manifest: manifest.clone(), pin: pack.pin, instance, used: Instant::now() };
        lock(&self.entries).insert(g, entry);
        Ok(manifest)
    }
}

/// Manifeste servi (mods et configs, nommé comme le groupe) et index des fichiers, si l'instance a encore le modpack
/// épinglé par le groupe (`pack_pin_hash` : sans configs, sans nom).
fn build_group_manifest(store: &InstanceStore, instance: &str, snap: &Path, pack: &GroupPack) -> Result<(Manifest, ServeIndex), Reach> {
    let refused = |e: core_lib::types::Error| {
        tracing::warn!("modpack de groupe non servi : {e}");
        Reach::NothingShared
    };
    let inst = store.get(instance).map_err(refused)?;
    let game_dir = store.game_dir(instance).map_err(refused)?;
    let opts = ManifestOptions { include_config: true, ..ManifestOptions::default() };
    let mut m = build_manifest(&inst, &game_dir, &opts).map_err(refused)?;
    if pack_pin_hash(&m) != pack.pin {
        tracing::warn!("modpack de groupe non servi : l'instance {instance} n'a plus le modpack du groupe");
        return Err(Reach::NothingShared);
    }
    // Les configs sont copiées puis hachées (le jeu les réécrit), comme pour une partie partagée.
    p2p_lib::snapshot::snapshot_config(&mut m, &game_dir, snap).map_err(refused)?;
    m.name = pack.name.clone();
    let index = ServeIndex::from_manifest_with(&m, |rel| {
        if rel.starts_with(p2p_lib::snapshot::SNAPSHOT_PREFIX) {
            snap.join(rel)
        } else {
            game_dir.join(rel)
        }
    })
    .map_err(refused)?;
    Ok((m, index))
}

/// Source du canal de manifeste (requête `G`).
pub struct GroupPackServer(pub Arc<GroupPacks>);

impl GroupPackSource for GroupPackServer {
    fn group_manifest(&self, peer: &str, group: [u8; 16]) -> GroupPackFuture {
        let (packs, peer) = (self.0.clone(), peer.to_string());
        Box::pin(async move { packs.manifest_for(&peer, GroupId(group)).await })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core_lib::types::{Loader, LoaderSpec};

    const ME: PeerKey = [1; 32];
    const BOB: PeerKey = [2; 32];
    const EVE: PeerKey = [3; 32];
    const G: GroupId = GroupId([9; 16]);

    struct View(Mutex<GroupPack>);

    impl GroupView for View {
        fn me(&self) -> PeerKey {
            ME
        }
        fn members(&self, g: &GroupId) -> Option<Vec<PeerKey>> {
            (*g == G).then(|| vec![ME, BOB])
        }
        fn pack(&self, g: &GroupId) -> Option<GroupPack> {
            (*g == G).then(|| lock(&self.0).clone())
        }
    }

    fn hexk(k: PeerKey) -> String {
        hex::encode(k)
    }

    /// Instance avec un mod et une config ; renvoie (magasin, instance, empreinte du modpack).
    fn setup(dir: &Path) -> (Arc<InstanceStore>, String, String) {
        let store = Arc::new(InstanceStore::new(dir.join("instances")));
        let inst = store.create("Pack", "1.21.1", LoaderSpec { loader: Loader::Fabric, version: "0.16.5".into() }, 2048).unwrap();
        let gd = store.game_dir(&inst.id).unwrap();
        std::fs::create_dir_all(gd.join("mods")).unwrap();
        std::fs::create_dir_all(gd.join("config")).unwrap();
        std::fs::write(gd.join("mods/a.jar"), vec![7u8; 4000]).unwrap();
        std::fs::write(gd.join("config/a.toml"), b"x = 1").unwrap();
        let m = build_manifest(&inst, &gd, &ManifestOptions::default()).unwrap();
        (store, inst.id, pack_pin_hash(&m))
    }

    fn packs(dir: &Path, pack: GroupPack, store: Arc<InstanceStore>) -> (Arc<GroupPacks>, Arc<View>) {
        let view = Arc::new(View(Mutex::new(pack)));
        (GroupPacks::new(view.clone(), store, dir.join("snap")), view)
    }

    #[tokio::test]
    async fn sert_le_modpack_aux_seuls_autres_membres() {
        let dir = tempfile::tempdir().unwrap();
        let (store, inst, pin) = setup(dir.path());
        let pack = GroupPack { name: "Les copains".into(), pin, instance: Some(inst) };
        let (p, _) = packs(dir.path(), pack, store);
        assert_eq!(p.manifest_for(&hexk(EVE), G).await.unwrap_err(), Reach::NotInvited, "pas membre");
        assert_eq!(p.manifest_for(&hexk(ME), G).await.unwrap_err(), Reach::NotInvited, "moi");
        assert_eq!(p.manifest_for(&hexk(BOB), GroupId([8; 16])).await.unwrap_err(), Reach::NotInvited, "autre groupe");
        assert!(p.hosts().is_empty());
        let m = p.manifest_for(&hexk(BOB), G).await.unwrap();
        assert_eq!(m.name, "Les copains");
        let paths: Vec<&str> = m.files.iter().map(|f| f.path.as_str()).collect();
        assert!(paths.contains(&"mods/a.jar") && paths.contains(&"config/a.toml"), "{paths:?}");
        let hosts = p.hosts();
        assert_eq!(hosts.len(), 1);
        assert!(hosts[0].check_peer(&hexk(BOB)).is_ok());
        assert!(hosts[0].check_peer(&hexk(EVE)).is_err());
        // Deuxième demande : même manifeste, sans recalcul.
        assert_eq!(p.manifest_for(&hexk(BOB), G).await.unwrap(), m);
        assert_eq!(p.hosts().len(), 1);
    }

    #[tokio::test]
    async fn ne_sert_rien_sans_instance_ni_avec_un_modpack_qui_a_change() {
        let dir = tempfile::tempdir().unwrap();
        let (store, inst, pin) = setup(dir.path());
        let pack = GroupPack { name: "G".into(), pin: pin.clone(), instance: None };
        let (p, view) = packs(dir.path(), pack, store.clone());
        assert_eq!(p.manifest_for(&hexk(BOB), G).await.unwrap_err(), Reach::NothingShared);
        lock(&view.0).instance = Some(inst.clone());
        std::fs::write(store.game_dir(&inst).unwrap().join("mods/b.jar"), b"ajout").unwrap();
        assert_eq!(p.manifest_for(&hexk(BOB), G).await.unwrap_err(), Reach::NothingShared, "mods différents du groupe");
        assert!(p.hosts().is_empty());
        // Réparée aussitôt : le refus récent évite de tout rehacher à chaque nouvel essai.
        std::fs::remove_file(store.game_dir(&inst).unwrap().join("mods/b.jar")).unwrap();
        assert_eq!(p.manifest_for(&hexk(BOB), G).await.unwrap_err(), Reach::NothingShared);
        lock(&p.refused).clear();
        assert!(p.manifest_for(&hexk(BOB), G).await.is_ok());
    }

    #[tokio::test]
    async fn nouveau_modpack_du_groupe_recalcule_le_manifeste() {
        let dir = tempfile::tempdir().unwrap();
        let (store, inst, pin) = setup(dir.path());
        let pack = GroupPack { name: "G".into(), pin, instance: Some(inst.clone()) };
        let (p, view) = packs(dir.path(), pack, store.clone());
        p.manifest_for(&hexk(BOB), G).await.unwrap();
        // Le groupe adopte un autre modpack (mise à jour) et l'instance suit.
        let gd = store.game_dir(&inst).unwrap();
        std::fs::write(gd.join("mods/b.jar"), b"ajout").unwrap();
        let m = build_manifest(&store.get(&inst).unwrap(), &gd, &ManifestOptions::default()).unwrap();
        lock(&view.0).pin = pack_pin_hash(&m);
        let m2 = p.manifest_for(&hexk(BOB), G).await.unwrap();
        assert!(m2.files.iter().any(|f| f.path == "mods/b.jar"));
    }
}
