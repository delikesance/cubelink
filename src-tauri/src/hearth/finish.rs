//! Fin de partie : révocation du bail, plantage et publication finale.

use super::*;

impl HearthRuntime {
    /// Le groupe a tranché une partie mal terminée : son bail ne compte plus.
    pub fn revoke_lease(&self, gid: &GroupId, holder: &PeerKey) {
        lock(&self.leases).revoke(gid, holder);
        self.emit_state();
    }

    /// Retient le plantage d'un serveur du groupe pour l'afficher (carte et page du serveur).
    pub(super) fn note_crash(&self, gid: GroupId, host: PeerKey, mod_hint: Option<String>) {
        let hint = mod_hint.map(|h| h.chars().take(MOD_HINT_MAX).collect::<String>()).filter(|h| !h.trim().is_empty());
        lock(&self.crashes).insert(gid, (host, hint));
    }

    /// Fin de la partie : le serveur s'arrête, le monde est publié (version `Session`), le bail est relâché.
    /// Rend la version publiée.
    ///
    /// Si le serveur a planté (mort seul avec un code d'erreur), rien n'est publié : cela propagerait peut-être le chunk
    /// qui fait planter le serveur (§ 7.5). Le monde est mis de côté comme une fin de partie non publiée (l'hôte le publie
    /// ou le jette), la tête reste le dernier point de reprise et le bail est relâché avec `Crashed`.
    pub async fn finish_hosting(self: &Arc<Self>, gid: GroupId) -> Result<Option<SignedVersion>, String> {
        self.finish_hosting_with(gid, StopMode::Normal).await
    }

    /// [`Self::finish_hosting`] avec le mode d'arrêt. En [`StopMode::Shutdown`] : annonce aux joueurs, `stop` borné, aucune
    /// publication (le marqueur de session reste, sauf si personne n'est jamais entré), `LeaseRelease { Shutdown }` portant
    /// le dernier point de reprise, envoi borné, pas de ramasse-miettes. Un plantage garde la priorité (monde mis de côté,
    /// raison `Crashed`).
    pub async fn finish_hosting_with(
        self: &Arc<Self>,
        gid: GroupId,
        mode: StopMode,
    ) -> Result<Option<SignedVersion>, String> {
        let host = lock(&self.active).remove(&gid).ok_or("aucun serveur n'est lancé pour ce groupe")?;
        host.stopping.store(true, Ordering::SeqCst);
        for t in std::mem::take(&mut *lock(&host.tasks)) {
            t.abort();
        }
        let shutdown = mode == StopMode::Shutdown;
        if shutdown && host.players() > 0 {
            host.server.say(SHUTDOWN_ANNOUNCEMENT).await;
        }
        host.server.stop(if shutdown { SERVER_STOP_GRACE_SHUTDOWN } else { SERVER_STOP_GRACE }).await;
        let dir = host.server.world_dir();
        let tip = *lock(&host.tip);
        let crash = lock(&host.crashed).take();
        let published = if crash.is_some() {
            Ok(None)
        } else if shutdown {
            // Pas de publication : le monde reste sur le disque, le marqueur de session aussi (voir plus bas).
            Ok(None)
        } else if dir.is_dir() {
            self.publish_version(gid, &dir, VersionKind::Session, tip, host.started.elapsed().as_secs()).await.map(Some)
        } else {
            Ok(None)
        };
        match (&published, &crash) {
            // Plantage : le marqueur reste jusqu'à la mise de côté ; si elle échoue, le prochain « Jouer » la refait.
            (_, Some(c)) => {
                self.note_crash(gid, self.me, c.mod_hint.clone());
                if !host.ever_joined.load(Ordering::SeqCst) {
                    // Personne n'est jamais entré : rien à garder, pas de « fin de partie non publiée » à gérer.
                    self.clear_session_marker(&gid);
                } else if let Err(e) = self.shelve_unpublished_world(gid).await {
                    eprintln!("[cubelink] groupe {gid} : le monde du serveur planté n'a pas pu être mis de côté : {e}");
                }
            }
            (Ok(Some(v)), None) => {
                self.set_materialized(&gid, Some(v.id()));
                self.clear_session_marker(&gid);
            }
            // Arrêt de la machine : le monde n'est pas publié, le marqueur reste pour que le prochain « Jouer » le mette de
            // côté. Personne n'est jamais entré : rien à garder.
            (Ok(None), None) if shutdown && host.ever_joined.load(Ordering::SeqCst) => {}
            // Pas de dossier de monde : rien à publier. Une publication en échec laisse le marqueur : le prochain « Jouer »
            // mettra le monde de côté au lieu de l'écraser.
            (Ok(None), None) => self.clear_session_marker(&gid),
            (Err(_), None) => {}
        }
        // Après un plantage ou un arrêt de la machine, la tête annoncée est le dernier point de reprise publié (la base de
        // la partie sinon).
        let vid = match &crash {
            Some(_) => tip.map(|t| t.0),
            None if shutdown => tip.map(|t| t.0),
            None => published.as_ref().ok().and_then(|v| v.as_ref().map(SignedVersion::id)),
        };
        let l = lock(&host.lease).clone();
        let reason = release_reason(host.fenced.load(Ordering::SeqCst), crash.as_ref(), mode);
        let visit: Visit = Arc::new(move |c| {
            let reason = reason.clone();
            Box::pin(async move { c.release_lease(&gid, l.lease_id, l.seq, reason, vid).await })
        });
        if shutdown {
            if tokio::time::timeout(RELEASE_BROADCAST_SHUTDOWN, self.broadcast(gid, true, visit)).await.is_err() {
                eprintln!("[cubelink] groupe {gid} : la fin de partie n'a pas atteint tous les membres avant l'arrêt de la machine");
            }
        } else {
            self.broadcast(gid, true, visit).await;
        }
        self.access.close_group(&gid);
        if !shutdown {
            self.gc_versions(gid).await;
        }
        self.emit_state();
        published
    }
}
