//! Partie en cours : renouvellement du bail, points de reprise, arrêt anticipé.

use super::*;

impl HearthRuntime {
    /// Lance le renouvellement du bail, les points de reprise et la surveillance du serveur.
    pub fn run_hosting(self: &Arc<Self>, host: &Arc<ActiveHost>) {
        let (rt, h) = (self.clone(), host.clone());
        let renew = spawn(async move {
            loop {
                tokio::time::sleep(LEASE_RENEW_INTERVAL).await;
                if rt.renew_tick(&h).await == RenewTick::Fenced {
                    break;
                }
            }
        });
        let (rt, h) = (self.clone(), host.clone());
        let checkpoints = spawn(async move {
            loop {
                let every = lock(&rt.timings).checkpoint;
                tokio::time::sleep(every).await;
                rt.checkpoint_tick(&h).await;
            }
        });
        let (rt, h) = (self.clone(), host.clone());
        let idle = spawn(async move {
            let mut idle_since: Option<Instant> = None;
            loop {
                let t = *lock(&rt.timings);
                tokio::time::sleep(t.idle_poll).await;
                if h.players() > 0 {
                    idle_since = None;
                    continue;
                }
                let since = *idle_since.get_or_insert_with(Instant::now);
                if since.elapsed() >= t.idle_stop {
                    tracing::info!(
                        "serveur du groupe {} arrêté : aucun joueur depuis {} min",
                        h.group,
                        t.idle_stop.as_secs() / 60
                    );
                    // Tâche détachée, comme `watch` : la fin de partie abandonne les tâches de l'hôte, dont celle-ci.
                    let (rt, gid) = (rt.clone(), h.group);
                    spawn(async move { rt.idle_stop(gid).await });
                    break;
                }
            }
        });
        let (rt, h) = (self.clone(), host.clone());
        let watch = spawn(async move {
            let code = h.server.wait_exit().await;
            if !h.stopping.load(Ordering::SeqCst) {
                // Un code non nul sans arrêt demandé est un plantage (ou un processus tué : `-1`). Code 0 : le serveur a
                // fini proprement (un `/stop` tapé dans sa console), son monde est complet et se publie comme une fin normale.
                if code != 0 {
                    let mod_hint = diagnose_failure(&h.server.recent_lines(CRASH_TAIL_LINES));
                    tracing::warn!(
                        "le serveur du groupe {} a planté (code {code}, mod probable : {mod_hint:?})",
                        h.group
                    );
                    *lock(&h.crashed) = Some(CrashInfo { code, mod_hint });
                } else {
                    tracing::warn!("le serveur du groupe {} s'est arrêté seul", h.group);
                }
                // Tâche détachée : la fin de partie abandonne les tâches de l'hôte, dont celle-ci. Lancée d'ici, elle serait
                // annulée à son premier point d'attente (la publication) et le plantage ne serait jamais traité jusqu'au bout.
                let gid = h.group;
                spawn(async move { rt.host_ended(gid).await });
            }
        });
        lock(&host.tasks).extend([renew, checkpoints, idle, watch]);
    }

    /// Le serveur d'une partie s'est arrêté seul : l'application ferme tout (partage, accès, état de lancement) ; sans
    /// application branchée, on termine seulement la partie (publication, bail).
    pub(super) async fn host_ended(self: &Arc<Self>, gid: GroupId) {
        let hook = lock(&self.end_hook).clone();
        match hook {
            Some(h) => h(gid).await,
            None => {
                let _ = self.finish_hosting(gid).await;
            }
        }
    }

    /// Un tour de la boucle des points de reprise : sauté si personne n'a joué depuis le précédent (le monde n'a pas pu
    /// changer). Un point en échec est retenté au tour suivant.
    pub(super) async fn checkpoint_tick(self: &Arc<Self>, host: &Arc<ActiveHost>) {
        if !host.played_since_checkpoint.swap(false, Ordering::SeqCst) && host.players() == 0 {
            return;
        }
        if let Err(e) = self.checkpoint(host).await {
            host.played_since_checkpoint.store(true, Ordering::SeqCst);
            eprintln!("[cubelink] point de reprise du groupe {} : {e}", host.group);
        }
    }

    /// Publie le monde de `dir` sauf s'il est identique à la version `tip` (même collection) : alors rien n'est signé ni mis
    /// en file d'envoi, et on rend `None`. Aucune suspension entre la publication des fichiers et l'enregistrement.
    pub(super) async fn publish_if_changed(
        self: &Arc<Self>,
        gid: GroupId,
        dir: &Path,
        tip: Option<(VersionId, u64)>,
        played_secs: u64,
    ) -> Result<Option<SignedVersion>, String> {
        let pw: PublishedWorld = self.world()?.publish_dir(&gid, dir).await.map_err(|e| e.to_string())?;
        if tip.and_then(|t| self.version(&gid, &t.0)).is_some_and(|v| v.header.collection == pw.collection) {
            return Ok(None);
        }
        self.record_version(gid, VersionKind::Checkpoint, tip, played_secs, pw.collection, pw.total_size).map(Some)
    }

    /// Point de reprise : le serveur cesse d'écrire, le monde est publié, le serveur reprend. Rend `None` quand le monde est
    /// identique à la dernière version de la chaîne (rien n'est publié).
    pub async fn checkpoint(self: &Arc<Self>, host: &Arc<ActiveHost>) -> Result<Option<SignedVersion>, String> {
        let begun = host.server.flush_begin().await;
        let published = if begun.is_ok() {
            let dir = host.server.world_dir();
            let tip = *lock(&host.tip);
            Some(self.publish_if_changed(host.group, &dir, tip, host.started.elapsed().as_secs()).await)
        } else {
            None
        };
        // La version est déjà enregistrée et en file d'envoi : elle devient le parent de la suivante quoi qu'il arrive
        // ensuite. Sinon la `Session` finale aurait le même parent et le groupe verrait une fourche après une partie normale.
        // Cette avance doit rester AVANT tout `await` : `flush_end` attend `save-on` (jusqu'à 30 s) et `finish_hosting` peut
        // annuler cette tâche pendant l'attente ; entre l'enregistrement de la version et l'avance du tip, il n'y a aucune
        // suspension, donc aucune annulation possible.
        if let Some(Ok(Some(v))) = &published {
            *lock(&host.tip) = Some((v.id(), v.header.number));
            // Si la partie se termine mal après ce point, la fin de partie repartira de lui.
            if let Err(e) = self.write_session_marker(&host.group, Some((v.id(), v.header.number))) {
                eprintln!("[cubelink] marqueur de session non mis à jour : {e}");
            }
        }
        // `save-on` est toujours tenté, même si `save-off` n'a pas confirmé (la commande a pu partir sans réponse).
        let resumed = host.server.flush_end().await;
        begun?;
        let v = published.ok_or("point de reprise non fait")??;
        resumed?;
        Ok(v)
    }

    /// Le serveur est resté vide trop longtemps : fin de partie complète, comme `yield_hosting` (publication de la `Session`
    /// si quelqu'un est entré, bail relâché, partage fermé par `end_hook`). Si personne n'est jamais entré, il n'y a rien à
    /// publier : le serveur est seulement arrêté.
    pub(super) async fn idle_stop(self: &Arc<Self>, gid: GroupId) {
        let Some(host) = self.active(&gid) else { return };
        // Un joueur a pu entrer depuis que la surveillance a constaté le vide (la tâche est détachée) : le serveur reste.
        if host.players() > 0 {
            return;
        }
        if !host.ever_joined.load(Ordering::SeqCst) {
            self.abort_hosting(gid).await;
        }
        self.host_ended(gid).await;
    }

    /// Un autre bail l'emporte pendant que mon serveur est vide : fin de partie complète, comme l'auto-exclusion après
    /// veille. Le jeu depuis le dernier point de reprise est publié comme branche (`Suspend`), puis l'application ferme le
    /// partage, le tunnel et l'état de lancement (`end_hook`). Si personne n'est jamais entré, il n'y a rien à publier :
    /// le serveur est seulement arrêté, puis le partage fermé. `host.fenced` est déjà posé par l'appelant.
    pub(super) async fn yield_hosting(self: &Arc<Self>, host: Arc<ActiveHost>) {
        let gid = host.group;
        if host.ever_joined.load(Ordering::SeqCst) {
            // `save-all flush`, puis `save-on` : l'arrêt qui suit enregistre le monde (`save-off` l'en empêcherait).
            if host.server.flush_begin().await.is_ok() {
                let _ = host.server.flush_end().await;
            }
            // Un joueur est entré pendant l'écriture : le serveur reste, la prochaine annonce du bail adverse réessaiera.
            if host.players() > 0 {
                host.fenced.store(false, Ordering::SeqCst);
                return;
            }
            self.host_ended(gid).await;
        } else {
            self.abort_hosting(gid).await;
            self.host_ended(gid).await;
        }
    }

    /// Abandonne l'hébergement sans rien publier (un autre membre a gardé la main au démarrage, avant tout joueur) : le
    /// serveur est arrêté, le bail relâché.
    pub async fn abort_hosting(self: &Arc<Self>, gid: GroupId) {
        let Some(host) = lock(&self.active).remove(&gid) else { return };
        host.stopping.store(true, Ordering::SeqCst);
        for t in std::mem::take(&mut *lock(&host.tasks)) {
            t.abort();
        }
        host.server.stop(Duration::from_secs(20)).await;
        // Si personne n'est jamais entré, il n'y a rien à publier : le marqueur tombe. Sinon (tout le monde est parti après
        // une vraie partie) il reste, et le prochain « Jouer » met ce monde de côté au lieu de l'écraser (§ 7.5).
        if !host.ever_joined.load(Ordering::SeqCst) {
            self.clear_session_marker(&gid);
        }
        let l = lock(&host.lease).clone();
        let visit: Visit = Arc::new(move |c| {
            Box::pin(async move { c.release_lease(&gid, l.lease_id, l.seq, ReleaseReason::Handover, None).await })
        });
        self.broadcast(gid, true, visit).await;
        self.access.close_group(&gid);
        self.emit_state();
    }
}
