//! Passage d'envoi : remise des entrées aux cibles, quorum, boucle d'envoi.

use std::sync::Arc;
use std::time::Duration;

use futures_util::future::join_all;
use futures_util::stream::{FuturesUnordered, StreamExt};
use tokio::sync::{watch, Semaphore};
use tokio::task::JoinHandle;

use super::{
    DrainReport, EntryOutcome, Outbox, OutboxEntry, PushError, Replica, ReplicaKind, MAX_PARALLEL_ENTRIES, PUSH_TIMEOUT,
};
use crate::util::lock;

impl Outbox {
    /// Un passage : pousse chaque entrée vers les cibles joignables de `reachable`. Un seul passage à la fois
    /// (un deuxième appel simultané rend `busy` sans rien faire). Les entrées avancent en parallèle (au plus
    /// [`MAX_PARALLEL_ENTRIES`], la plus ancienne en premier) et, dans une entrée, chaque cible est indépendante.
    pub async fn drain(&self, reachable: &[Arc<dyn Replica>]) -> DrainReport {
        let Ok(_guard) = self.drain_lock.try_lock() else {
            return DrainReport { busy: true, pending: self.len(), ..Default::default() };
        };
        let permits = Arc::new(Semaphore::new(MAX_PARALLEL_ENTRIES));
        let todo: Vec<OutboxEntry> = self.pending().into_iter().filter(|e| e.failed.is_none()).collect();
        let outcomes = join_all(todo.into_iter().map(|entry| {
            let permits = permits.clone();
            async move {
                let _permit = permits.acquire_owned().await.ok();
                let id = entry.id();
                (id, self.drain_entry(entry, reachable).await)
            }
        }))
        .await;
        let mut report = DrainReport::default();
        for (id, out) in outcomes {
            if out.delivered {
                report.delivered.push(id);
            }
            report.failures.extend(out.failures);
        }
        report.pending = self.len();
        report
    }

    /// Pousse une entrée vers toutes ses cibles à la fois, et note chaque résultat dès qu'il arrive.
    async fn drain_entry(&self, entry: OutboxEntry, reachable: &[Arc<dyn Replica>]) -> EntryOutcome {
        let (id, group) = (entry.id(), entry.group_id());
        let (others, quorum) = self.counts(&group);
        let mut out = EntryOutcome::default();
        if self.live_stored(&entry) >= quorum {
            // Le groupe a rétréci depuis les accusés : ils suffisent maintenant.
            out.delivered = self.remove(&id).is_ok();
            return out;
        }
        let targets = reachable.iter().filter(|r| {
            r.serves(&group)
                && match r.kind() {
                    ReplicaKind::Guardian => !entry.delivered.contains(&r.id()),
                    ReplicaKind::Member => !entry.stored.contains(&r.id()) && !entry.refused.contains_key(&r.id()),
                }
        });
        let mut pushes = FuturesUnordered::new();
        for r in targets {
            let entry = &entry;
            pushes.push(async move {
                let res = match tokio::time::timeout(PUSH_TIMEOUT, r.push(entry)).await {
                    Ok(res) => res,
                    Err(_) => Err(PushError::new("délai dépassé")),
                };
                (r.id(), r.kind(), res)
            });
        }
        while let Some((rid, kind, res)) = pushes.next().await {
            let mut map = lock(&self.entries);
            // Retirée entre-temps (regroupée, groupe oublié) : on ne recrée rien sur le disque.
            let Some(cur) = map.get_mut(&id) else { break };
            let before = cur.clone();
            match res {
                Ok(()) => {
                    if kind == ReplicaKind::Member {
                        cur.stored.insert(rid);
                    } else {
                        cur.delivered.insert(rid);
                    }
                }
                Err(e) => {
                    let text: String = e.message.chars().filter(|c| !c.is_control()).take(200).collect();
                    cur.attempts = cur.attempts.saturating_add(1);
                    if e.refused && kind == ReplicaKind::Member {
                        cur.last_error = Some(format!("refusée : {text}"));
                        cur.refused.insert(rid.clone(), text.clone());
                        // Même avec tous les autres membres, le quorum n'est plus atteignable.
                        let stored = self.live_stored(cur);
                        let possible = stored + others.saturating_sub(stored + cur.refused.len());
                        if possible < quorum {
                            cur.failed = Some(text.clone());
                        }
                    } else {
                        cur.last_error = Some(text.clone());
                    }
                    out.failures.push((id, rid, text));
                }
            }
            if self.live_stored(cur) >= quorum {
                drop(map);
                out.delivered = self.remove(&id).is_ok();
                // Les remises encore en cours sont abandonnées : le membre lent rattrape de son côté.
                break;
            }
            if *cur != before && self.persist(cur).is_err() {
                // Le disque refuse : l'entrée reste telle quelle en file.
                *cur = before;
            }
            if cur.failed.is_some() {
                break;
            }
        }
        out
    }

    /// Lance la boucle d'envoi : un passage toutes les `interval`, ou tout de suite sur [`Self::wake`] /
    /// nouvelle entrée. `reachable` donne les cibles joignables à cet instant. S'arrête quand le handle est
    /// abandonné ou que [`DrainTask::stop`] est appelé. Doit être appelé depuis un runtime tokio.
    pub fn spawn_drain_loop(
        self: &Arc<Self>,
        reachable: Arc<dyn Fn() -> Vec<Arc<dyn Replica>> + Send + Sync>,
        interval: Duration,
    ) -> DrainTask {
        let (stop, mut stopped) = watch::channel(false);
        let this = Arc::clone(self);
        let handle = tokio::spawn(async move {
            let mut ticker = tokio::time::interval(interval.max(Duration::from_millis(50)));
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tokio::select! {
                    _ = ticker.tick() => {}
                    () = this.wake.notified() => {}
                    r = stopped.changed() => {
                        if r.is_err() || *stopped.borrow() {
                            return;
                        }
                    }
                }
                if !this.is_empty() {
                    let targets = reachable();
                    this.drain(&targets).await;
                }
            }
        });
        DrainTask { stop, handle: Some(handle) }
    }
}
/// Poignée de la boucle d'envoi.
pub struct DrainTask {
    stop: watch::Sender<bool>,
    handle: Option<JoinHandle<()>>,
}

impl DrainTask {
    /// Arrête la boucle et attend sa fin.
    pub async fn stop(mut self) {
        let _ = self.stop.send(true);
        if let Some(h) = self.handle.take() {
            let _ = h.await;
        }
    }
}

impl Drop for DrainTask {
    fn drop(&mut self) {
        let _ = self.stop.send(true);
    }
}
