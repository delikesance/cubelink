//! Accès au runtime : groupes, métadonnées, options et parties en cours.

use super::*;

impl HearthRuntime {
    /// Les groupes dont ce PC héberge le serveur.
    pub fn active_groups(&self) -> Vec<GroupId> {
        lock(&self.active).keys().copied().collect()
    }

    /// Verrou de la fermeture générale (voir `AppState::hearth_stop_all`) : le second appelant attend le premier.
    pub async fn stop_all_guard(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.stop_all.lock().await
    }

    pub fn set_launcher(&self, l: Arc<dyn ClientLauncher>) {
        *lock(&self.launcher) = l;
    }

    pub fn launcher(&self) -> Arc<dyn ClientLauncher> {
        lock(&self.launcher).clone()
    }

    /// Le monde de cette version est-il en entier sur ce PC ?
    pub fn world_complete(&self, v: &SignedVersion) -> bool {
        lock(&self.complete).contains(&v.header.collection)
    }

    /// Versions encore en file d'envoi.
    pub fn pending_outbox(&self) -> usize {
        self.outbox.len()
    }

    pub fn world(&self) -> Result<&WorldStore, String> {
        self.world
            .get()
            .ok_or_else(|| "le réseau entre amis est en cours de démarrage, réessayez dans un instant".to_string())
    }

    pub(super) fn net(&self) -> Result<HearthNet, String> {
        lock(&self.net)
            .clone()
            .ok_or_else(|| "le réseau entre amis est en cours de démarrage, réessayez dans un instant".to_string())
    }

    pub fn emit_json<T: Serialize>(&self, name: &str, payload: &T) {
        if let Ok(v) = serde_json::to_value(payload) {
            (self.emit)(name, v);
        }
    }

    /// Arrête les boucles de fond (fermeture de l'application, tests).
    pub async fn shutdown(&self) {
        for h in std::mem::take(&mut *lock(&self.background)) {
            h.abort();
        }
        let hosts: Vec<Arc<ActiveHost>> = lock(&self.active).values().cloned().collect();
        for h in hosts {
            h.stopping.store(true, Ordering::SeqCst);
            for t in std::mem::take(&mut *lock(&h.tasks)) {
                t.abort();
            }
            // Un serveur qui survit à Cubelink garde le monde verrouillé : il est arrêté proprement (le monde est
            // publié par `stop_all_hosting`, qui passe avant dans la fermeture normale de l'application).
            h.server.stop(SERVER_STOP_GRACE).await;
        }
        let starting: Vec<Arc<StartingHost>> = lock(&self.starting).drain().map(|(_, s)| s).collect();
        for s in starting {
            if let Some(t) = lock(&s.task).take() {
                t.abort();
            }
        }
        if let Ok(w) = self.world() {
            let _ = w.shutdown().await;
        }
        // Lâche le point de terminaison : sinon son socket UDP reste lié tant que l'état de l'app vit.
        lock(&self.net).take();
    }

    pub(super) fn group(&self, id: &GroupId) -> Option<Arc<Mutex<Group>>> {
        lock(&self.groups).get(id).cloned()
    }

    pub(super) fn with_group<R>(&self, id: &GroupId, f: impl FnOnce(&mut Group) -> R) -> Result<R, String> {
        let g = self.group(id).ok_or("groupe introuvable")?;
        let mut guard = lock(&g);
        Ok(f(&mut guard))
    }

    pub fn state(&self, id: &GroupId) -> Option<GroupState> {
        self.group(id).map(|g| lock(&g).state().clone())
    }

    pub fn group_ids(&self) -> Vec<GroupId> {
        let mut v: Vec<GroupId> = lock(&self.groups).keys().copied().collect();
        v.sort();
        v
    }

    pub fn parse_id(s: &str) -> Result<GroupId, String> {
        GroupId::from_hex(s).ok_or_else(|| "identifiant de groupe invalide".to_string())
    }

    pub fn require_state(&self, id: &GroupId) -> Result<GroupState, String> {
        self.state(id).ok_or_else(|| "ce groupe n'existe plus".to_string())
    }

    pub(super) fn others(&self, st: &GroupState) -> Vec<PeerKey> {
        st.members.iter().copied().filter(|k| *k != self.me).collect()
    }

    pub fn name_of(&self, k: &PeerKey) -> String {
        if *k == self.me {
            return "Toi".to_string();
        }
        match self.friends.get_friend(&key_hex(k)) {
            Ok(Some(f)) if !f.name.is_empty() => f.name,
            _ => short(k),
        }
    }

    pub(super) fn lite(&self, st: &GroupState, k: &PeerKey) -> HearthMemberLite {
        HearthMemberLite {
            public_key: key_hex(k),
            name: self.name_of(k),
            online: *k == self.me || self.is_online(&st.id, k),
        }
    }

    /// Test : fait croire que `key` n'a pas donné signe de vie depuis `days` jours (la règle des 7 jours se joue sur
    /// l'horloge, qu'un test ne peut pas avancer).
    #[doc(hidden)]
    pub fn test_set_last_seen_days_ago(&self, gid: &GroupId, key: &PeerKey, days: i64) {
        let t = now_secs() - days * 86_400;
        lock(&self.meta).groups.entry(gid.to_hex()).or_default().seen.insert(key_hex(key), t);
    }

    pub fn is_online(&self, gid: &GroupId, k: &PeerKey) -> bool {
        lock(&self.status).get(&(*gid, *k)).is_some_and(|s| s.online)
    }

    pub(super) fn mark_seen(&self, gid: &GroupId, k: &PeerKey) {
        let now = now_secs();
        let mut meta = lock(&self.meta);
        meta.groups.entry(gid.to_hex()).or_default().seen.insert(key_hex(k), now);
    }

    pub(super) fn save_meta(&self) {
        let _io = lock(&self.meta_io);
        let data = serde_json::to_vec_pretty(&*lock(&self.meta)).unwrap_or_default();
        if let Err(e) = write_atomic(&self.root.join("meta.json"), &data) {
            tracing::warn!("métadonnées Hearth non enregistrées : {e}");
        }
    }

    pub(super) fn update_meta<R>(&self, gid: &GroupId, f: impl FnOnce(&mut GroupMeta) -> R) -> R {
        let r = f(lock(&self.meta).groups.entry(gid.to_hex()).or_default());
        self.save_meta();
        r
    }

    pub(super) fn meta_of(&self, gid: &GroupId) -> GroupMeta {
        lock(&self.meta).groups.get(&gid.to_hex()).cloned().unwrap_or_default()
    }

    pub fn instance_of(&self, gid: &GroupId) -> Option<String> {
        self.meta_of(gid).instance_id.filter(|id| self.instances.get(id).is_ok())
    }

    pub fn set_instance(&self, gid: &GroupId, instance_id: Option<String>) {
        self.update_meta(gid, |m| m.instance_id = instance_id);
        self.emit_state();
    }

    pub fn keep_background(&self, gid: &GroupId) -> bool {
        self.meta_of(gid).keep_background
    }

    pub fn set_keep_background(&self, gid: &GroupId, on: bool) {
        self.update_meta(gid, |m| m.keep_background = on);
    }

    /// Interrupteur de sécurité : Hearth est-il actif sur ce PC ?
    pub fn enabled(&self) -> bool {
        lock(&self.meta).hearth_enabled
    }

    /// Active ou coupe Hearth. Coupé : l'accueil masque la section, les commandes refusent et le protocole
    /// `cubelink/hearth/1` refuse tous les pairs, et les sondes, invitations en attente, synchros et envois de la file sont inertes ; un serveur déjà lancé n'est pas touché (l'arrêt reste possible).
    pub fn set_enabled(&self, on: bool) {
        lock(&self.meta).hearth_enabled = on;
        self.save_meta();
        self.emit_state();
    }

    /// Refus clair des commandes `hearth_*` tant que l'interrupteur est coupé.
    pub fn require_enabled(&self) -> Result<(), String> {
        if self.enabled() {
            Ok(())
        } else {
            Err(HEARTH_DISABLED.to_string())
        }
    }

    pub fn eula_accepted(&self) -> bool {
        lock(&self.meta).eula_accepted
    }

    pub fn accept_eula(&self) {
        lock(&self.meta).eula_accepted = true;
        self.save_meta();
    }

    pub fn materialized(&self, gid: &GroupId) -> Option<VersionId> {
        self.meta_of(gid).materialized.and_then(|s| VersionId::from_hex(&s))
    }

    pub fn set_materialized_version(&self, gid: &GroupId, v: VersionId) {
        self.set_materialized(gid, Some(v));
    }

    pub(super) fn set_materialized(&self, gid: &GroupId, v: Option<VersionId>) {
        self.update_meta(gid, |m| m.materialized = v.map(|v| v.to_hex()));
    }

    pub fn server_dir(&self, gid: &GroupId) -> PathBuf {
        self.store.group_dir(gid).join("server")
    }

    pub fn jar_cache(&self) -> PathBuf {
        self.root.join("jars")
    }

    pub fn set_play(&self, gid: &GroupId, p: Option<Play>) {
        {
            let mut m = lock(&self.play);
            match p {
                Some(p) => {
                    m.insert(*gid, p);
                }
                None => {
                    m.remove(gid);
                }
            }
        }
        self.emit_state();
    }

    /// Démarre un lancement si aucun n'est en cours pour ce groupe (atomique).
    pub fn try_begin_play(&self, gid: &GroupId, steps: &'static [&'static str]) -> bool {
        {
            let mut m = lock(&self.play);
            if m.contains_key(gid) {
                return false;
            }
            m.insert(*gid, Play::Launching { steps, index: 0 });
        }
        self.emit_state();
        true
    }

    /// Un lancement est en cours (installation du serveur, bail `Starting` déjà annoncé aux amis, ouverture du jeu) : ni
    /// serveur actif ni jeu pour l'instant, mais l'arrêt de l'application le laisserait orphelin.
    pub fn any_launching(&self) -> bool {
        lock(&self.play).values().any(|p| matches!(p, Play::Launching { .. }))
    }

    pub fn play_of(&self, gid: &GroupId) -> Option<Play> {
        lock(&self.play).get(gid).cloned()
    }

    pub fn active(&self, gid: &GroupId) -> Option<Arc<ActiveHost>> {
        lock(&self.active).get(gid).cloned()
    }

    pub fn any_active(&self) -> Option<Arc<ActiveHost>> {
        lock(&self.active).values().next().cloned()
    }
}
