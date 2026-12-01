//! Mondes non publiés mis de côté après une partie mal terminée.

use super::*;

impl HearthRuntime {
    /// Si le marqueur de session est là, `server/world` contient du jeu non publié (plantage du serveur ou du PC, Cubelink
    /// tué, fermeture plus longue que le délai) : le dossier est **déplacé** dans `server/orphans/<id>/world` (un renommage,
    /// donc instantané et sans copie), enregistré dans les métadonnées du groupe, et le marqueur est retiré. Rien n'est
    /// publié ni annoncé : l'hôte choisit ensuite (`orphan_publish`, `orphan_discard`). Si le déplacement échoue, rien
    /// n'est supprimé et l'erreur remonte. Rend `true` si un monde a été mis de côté.
    pub async fn shelve_unpublished_world(self: &Arc<Self>, gid: GroupId) -> Result<bool, String> {
        let dir = self.server_dir(&gid);
        let marker_path = dir.join(SESSION_MARKER);
        if !marker_path.exists() {
            return Ok(false);
        }
        // Un marqueur illisible reste un marqueur : on ne sait pas de quelle version la partie est partie, c'est tout.
        let marker: SessionMarker =
            std::fs::read(&marker_path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        let world = dir.join("world");
        let w = world.clone();
        let stats = tokio::task::spawn_blocking(move || world_stats(&w)).await.map_err(|e| e.to_string())?;
        let Some((newest, _)) = stats else {
            // Pas de monde, ou un dossier vide : rien à garder.
            let _ = std::fs::remove_file(&marker_path);
            return Ok(false);
        };
        let at = if newest > 0 { newest } else { now_secs() };
        let played_secs = if marker.started_at > 0 { (at - marker.started_at).max(0) as u64 } else { 0 };
        let orphans = dir.join("orphans");
        let existing: HashSet<String> = self.meta_of(&gid).orphans.iter().map(|o| o.id.clone()).collect();
        let mut id = now_secs().to_string();
        let mut n = 1;
        while existing.contains(&id) || orphans.join(&id).exists() {
            n += 1;
            id = format!("{}-{n}", now_secs());
        }
        let rec = OrphanRecord { id: id.clone(), at, played_secs, base: marker.base, base_number: marker.base_number };
        // L'enregistrement d'abord : un plantage entre les deux laisse une entrée sans dossier (retirée à la lecture), jamais
        // un dossier que personne ne sait retrouver.
        self.update_meta(&gid, |m| m.orphans.push(rec));
        let target = orphans.join(&id);
        let moved = match std::fs::create_dir_all(&target) {
            Ok(()) => crate::fs_patient::rename_patiently(&world, &target.join("world")).await,
            Err(e) => Err(e),
        };
        if let Err(e) = moved {
            self.update_meta(&gid, |m| m.orphans.retain(|o| o.id != id));
            let _ = std::fs::remove_dir(&target);
            return Err(format!(
                "Ta dernière partie n'a pas été publiée et n'a pas pu être mise de côté ({e}). Ferme Minecraft s'il est encore ouvert, puis réessaie. Rien n'a été supprimé."
            ));
        }
        let _ = std::fs::remove_file(&marker_path);
        self.emit_state();
        Ok(true)
    }

    /// Fins de partie mises de côté dont le dossier existe encore (les entrées sans dossier sont retirées).
    pub(super) fn live_orphans(&self, gid: &GroupId) -> Vec<OrphanRecord> {
        let dir = self.server_dir(gid).join("orphans");
        let all = self.meta_of(gid).orphans;
        if all.iter().all(|o| dir.join(&o.id).join("world").is_dir()) {
            return all;
        }
        self.update_meta(gid, |m| m.orphans.retain(|o| dir.join(&o.id).join("world").is_dir()));
        self.meta_of(gid).orphans
    }

    /// Nombre de fins de partie non publiées mises de côté pour ce groupe.
    pub fn orphan_count(&self, gid: &GroupId) -> usize {
        self.meta_of(gid).orphans.len()
    }

    pub(super) fn orphan_record(&self, gid: &GroupId, id: &str) -> Result<OrphanRecord, String> {
        self.live_orphans(gid)
            .into_iter()
            .find(|o| o.id == id)
            .ok_or_else(|| "cette partie n'existe plus sur ce PC".to_string())
    }

    /// Ce qu'il faut pour afficher les fins de partie de ce groupe (la plus récente d'abord). Lit le disque (taille).
    pub(super) fn orphans_view(&self, gid: &GroupId) -> Vec<HearthOrphan> {
        let dir = self.server_dir(gid).join("orphans");
        let mut v: Vec<HearthOrphan> = self
            .live_orphans(gid)
            .into_iter()
            .map(|o| HearthOrphan {
                size_bytes: dir_size(&dir.join(&o.id)),
                id: o.id,
                at: o.at,
                played_secs: o.played_secs,
                base_number: o.base_number,
            })
            .collect();
        v.sort_by(|a, b| b.at.cmp(&a.at).then(b.id.cmp(&a.id)));
        v
    }

    /// Publie une fin de partie mise de côté : une nouvelle `Session`, enfant de la version dont la partie était partie. Si
    /// le groupe a avancé entre-temps, c'est une fourche explicite que le groupe tranche ensuite (docs/hearth.md § 7.5).
    /// Hors du graphe jusqu'ici, elle y entre seulement maintenant et part alors en file d'envoi.
    pub async fn orphan_publish(self: &Arc<Self>, gid: GroupId, id: &str) -> Result<SignedVersion, String> {
        self.require_state(&gid)?;
        if self.active(&gid).is_some() || self.play_of(&gid).is_some() {
            return Err("arrête le serveur avant de publier cette partie".into());
        }
        let rec = self.orphan_record(&gid, id)?;
        let parent =
            match rec.base.as_deref().and_then(VersionId::from_hex).and_then(|b| self.version(&gid, &b)) {
                Some(b) => Some((b.id(), b.header.number)),
                // Sa version de départ n'est plus connue : on repart de la tête.
                None => match self.heads_of(&gid).unwrap_or_default().as_slice() {
                    [] => None,
                    [h] => Some((h.id(), h.header.number)),
                    _ => return Err(
                        "Deux versions du monde existent : choisis d'abord laquelle garder, puis publie cette partie."
                            .into(),
                    ),
                },
            };
        let world = self.server_dir(&gid).join("orphans").join(&rec.id).join("world");
        let v = self.publish_version(gid, &world, VersionKind::Session, parent, rec.played_secs).await?;
        self.remove_orphan(&gid, &rec)?;
        Ok(v)
    }

    /// Supprime une fin de partie mise de côté (choix explicite de l'hôte).
    pub async fn orphan_discard(self: &Arc<Self>, gid: GroupId, id: &str) -> Result<(), String> {
        self.require_state(&gid)?;
        let rec = self.orphan_record(&gid, id)?;
        self.remove_orphan(&gid, &rec)
    }

    pub(super) fn remove_orphan(&self, gid: &GroupId, rec: &OrphanRecord) -> Result<(), String> {
        let dir = self.server_dir(gid).join("orphans").join(&rec.id);
        if dir.exists() {
            std::fs::remove_dir_all(&dir).map_err(|e| format!("la partie n'a pas pu être supprimée : {e}"))?;
        }
        self.update_meta(gid, |m| m.orphans.retain(|o| o.id != rec.id));
        self.emit_state();
        Ok(())
    }
}
