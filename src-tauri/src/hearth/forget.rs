//! Vidage de la file d'envoi et sortie d'un groupe.

use super::*;

impl HearthRuntime {
    /// Versions de ce groupe encore en file d'envoi (une remise réussie à un membre retire l'entrée).
    pub(super) fn group_pending(&self, gid: &GroupId) -> Vec<(VersionId, u32, bool)> {
        self.outbox
            .pending()
            .iter()
            .filter(|e| e.group_id() == *gid)
            .map(|e| (e.id(), e.attempts, e.failed.is_some()))
            .collect()
    }

    /// Une version en file de ce groupe ne peut pas atteindre son quorum (`min(2, autres membres)` accusés), même avec
    /// tous les membres actuellement en ligne qui ne l'ont ni confirmée ni refusée.
    pub(super) fn quorum_out_of_reach(&self, gid: &GroupId) -> bool {
        let Some(st) = self.state(gid) else { return false };
        let others = self.others(&st);
        let need = others.len().clamp(1, 2);
        let others_hex: BTreeSet<String> = others.iter().map(key_hex).collect();
        let online: Vec<String> = others.iter().filter(|k| self.is_online(gid, k)).map(key_hex).collect();
        self.outbox.pending().iter().filter(|e| e.group_id() == *gid).any(|e| {
            let live = e.stored.iter().filter(|k| others_hex.contains(*k)).count();
            let more = online.iter().filter(|k| !e.stored.contains(*k) && !e.refused.contains_key(*k)).count();
            live + more < need
        })
    }

    /// Attend que la file d'envoi du groupe soit vidée, donc que chaque version ait été remise à `min(2, autres membres)`
    /// membres (#56 : `forget_now` jette ce qui reste en file). Rend `true` quand elle est vide. Rend `false` tout de suite
    /// si aucun membre ne répond, si trop peu répondent pour atteindre ce nombre, si une version a été refusée pour de bon
    /// ou si une remise vient d'échouer ; sinon au bout de `timeout`. Ne supprime rien : la boucle d'envoi continue en fond
    /// tant que le groupe existe.
    pub async fn flush_group_outbox(self: &Arc<Self>, gid: &GroupId, timeout: Duration) -> bool {
        let mut base = self.group_pending(gid);
        if base.is_empty() {
            return true;
        }
        // Présence fraîche : le cache peut dater de la dernière ronde (une minute) et garder en ligne un ami parti.
        if self.probe_round(*gid).await.answers.is_empty() {
            return false;
        }
        // Chaque version doit être remise à `min(2, autres membres)` membres (#99) : si trop peu sont en ligne pour y
        // arriver, inutile d'attendre cinq minutes.
        if self.quorum_out_of_reach(gid) {
            return false;
        }
        let deadline = Instant::now() + timeout;
        let mut last = usize::MAX;
        loop {
            let now = self.group_pending(gid);
            if now.is_empty() {
                self.emit_state();
                return true;
            }
            if now.len() != last {
                last = now.len();
                self.emit_state();
            }
            base.retain(|(id, ..)| now.iter().any(|(n, ..)| n == id));
            // Une version refusée pour de bon (`failed`) n'arrivera pas en attendant : sortie tout de suite. Sinon, il faut
            // qu'autant d'échecs de remise que de membres en ligne se soient ajoutés : un seul échec chez un seul membre
            // (un faux « en ligne ») ne suffit pas, les autres peuvent encore confirmer le quorum.
            let online = self
                .state(gid)
                .map_or(1, |st| self.others(&st).iter().filter(|k| self.is_online(gid, k)).count().max(1) as u32);
            let failed = now.iter().any(|(id, a, dead)| {
                *dead || base.iter().find(|(b, ..)| b == id).is_some_and(|(_, a0, _)| a.saturating_sub(*a0) >= online)
            });
            if failed || Instant::now() >= deadline {
                return false;
            }
            self.outbox.wake();
            tokio::time::sleep(LEAVE_FLUSH_POLL).await;
        }
    }

    /// Oublie le groupe sur ce PC (départ, retrait). L'état en mémoire disparaît tout de suite ; puis, dans l'ordre : le
    /// serveur actif est arrêté (tué après un délai), l'accès du groupe est fermé, les collections du groupe sont libérées
    /// dans le magasin de blobs, enfin les données du groupe sont supprimées du disque.
    pub fn forget_group(&self, gid: &GroupId) -> Result<(), String> {
        let rt = self.arc();
        let tail = self.forget_now(gid);
        let gid = *gid;
        spawn(async move {
            if let Err(e) = rt.forget_tail(gid, tail).await {
                tracing::warn!("groupe {gid} : suppression incomplète : {e}");
            }
        });
        Ok(())
    }

    /// Comme [`Self::forget_group`], en attendant la fin du ménage (arrêt du serveur, blobs, disque).
    pub async fn forget_group_wait(self: &Arc<Self>, gid: &GroupId) -> Result<(), String> {
        let tail = self.forget_now(gid);
        self.forget_tail(*gid, tail).await
    }

    /// Partie synchrone : retire l'état du groupe de la mémoire et rend ce qu'il reste à nettoyer.
    pub(super) fn forget_now(&self, gid: &GroupId) -> ForgetTail {
        let collections: HashSet<[u8; 32]> =
            self.with_group(gid, |g| g.graph().iter().map(|(_, v)| v.header.collection).collect()).unwrap_or_default();
        let host = lock(&self.active).remove(gid);
        if let Some(h) = &host {
            h.stopping.store(true, Ordering::SeqCst);
            for t in std::mem::take(&mut *lock(&h.tasks)) {
                t.abort();
            }
        }
        let starting = self.take_starting_entry(gid);
        // Plus de membre : l'accès est fermé tout de suite, avant même l'arrêt du serveur.
        self.access.close_group(gid);
        lock(&self.groups).remove(gid);
        lock(&self.leases).forget_group(gid);
        lock(&self.status).retain(|(g, _), _| g != gid);
        lock(&self.play).remove(gid);
        lock(&self.confirmations).remove(gid);
        lock(&self.crashes).remove(gid);
        for e in self.outbox.pending().into_iter().filter(|e| e.group_id() == *gid) {
            let _ = self.outbox.remove(&e.id());
        }
        lock(&self.meta).groups.remove(&gid.to_hex());
        self.save_meta();
        self.emit_state();
        ForgetTail { host, starting, collections }
    }

    pub(super) async fn forget_tail(self: &Arc<Self>, gid: GroupId, tail: ForgetTail) -> Result<(), String> {
        if let Some(h) = &tail.host {
            // `stop` tue le processus si l'arrêt propre dépasse le délai.
            h.server.stop(FORGET_STOP_GRACE).await;
        }
        let _ = tail.starting;
        if tail.host.is_some() {
            // Le partage du tunnel et l'état de lancement se ferment comme à la fin d'une partie.
            let hook = lock(&self.end_hook).clone();
            if let Some(hook) = hook {
                hook(gid).await;
            }
        }
        self.access.close_group(&gid);
        lock(&self.play).remove(&gid);
        if let Ok(world) = self.world() {
            for c in &tail.collections {
                lock(&self.complete).remove(c);
                let _ = world.release(&gid, c).await;
            }
        }
        let r = self.store.delete(&gid).map_err(|e| e.to_string());
        self.emit_state();
        r
    }
}
