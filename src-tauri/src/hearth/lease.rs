//! Décision d'hébergement, horloge et bail signé, marqueur de session.

use super::*;

/// Ce dont le runtime a besoin pour héberger.
#[derive(Clone)]
pub struct HostParams {
    pub instance_id: String,
    pub minecraft: String,
    pub loader: LoaderSpec,
    pub mods_src: PathBuf,
    pub ram_mb: u32,
    pub java_override: Option<PathBuf>,
    pub java_root: PathBuf,
}

impl HearthRuntime {
    /// La décision du bouton Jouer d'après le **cache** (sans réseau) : pour l'affichage et les choix qui n'agissent pas
    /// sur le monde. Avant de jouer, on décide sur une ronde fraîche : [`HearthRuntime::decision_for`].
    pub fn decision(&self, gid: &GroupId) -> Option<Decision> {
        let st = self.state(gid)?;
        let mut round = ProbeRound::default();
        for k in self.others(&st) {
            match lock(&self.status).get(&(*gid, k)).cloned() {
                Some(s) if s.online => round.answers.push(OnlineMember { key: k, latest: s.latest }),
                _ => round.unreachable.push(k),
            }
        }
        self.decision_for(gid, &round)
    }

    /// Membre dont la partie s'est mal terminée (bail expiré sans fin propre), s'il y en a un : nommé quand on héberge seul.
    pub fn unclean_holder(&self, gid: &GroupId) -> Option<PeerKey> {
        lock(&self.leases).unclean(gid, Instant::now()).into_iter().map(|l| l.holder).find(|h| *h != self.me)
    }

    /// La décision du bouton Jouer d'après une ronde de sondage qui vient d'avoir lieu ([`HearthRuntime::probe_round`]) :
    /// les réponses et les injoignables, jamais le cache seul.
    pub fn decision_for(&self, gid: &GroupId, round: &ProbeRound) -> Option<Decision> {
        let (st, graph) = self.with_group(gid, |g| (g.state().clone(), g.graph().clone())).ok()?;
        let table = lock(&self.leases);
        Some(decide_from(&st, &graph, &table, &self.me, round, false, Instant::now()))
    }

    /// Bail valide de ce titulaire dans la table (diagnostic et tests).
    pub fn lease_of_holder(&self, gid: &GroupId, holder: &PeerKey) -> Option<Lease> {
        lock(&self.leases).lease_of(gid, holder, Instant::now())
    }

    /// Horloges (injectables pour les tests : veille simulée).
    pub fn set_clock(&self, c: Arc<dyn Clock>) {
        *lock(&self.clock) = c;
    }

    pub(super) fn clock(&self) -> Arc<dyn Clock> {
        lock(&self.clock).clone()
    }

    /// Bail signé d'une nouvelle partie (`lease_id` imposé), à l'époque courante du groupe.
    pub(super) fn new_signed_lease(
        &self,
        gid: GroupId,
        phase: LeasePhase,
        base: Option<(VersionId, u64)>,
        lease_id: LeaseId,
    ) -> Lease {
        let l = match phase {
            LeasePhase::Starting => Lease::starting(gid, self.me, base),
            LeasePhase::Ready => Lease::new(gid, self.me, base),
        };
        self.resign(l.with_lease_id(lease_id))
    }

    /// Signe de nouveau un bail modifié, à l'époque courante.
    pub(super) fn resign(&self, l: Lease) -> Lease {
        let epoch = self.state(&l.group_id).map_or(l.epoch, |s| s.epoch);
        l.at_epoch(epoch).signed(&*self.identity)
    }

    /// Point (époque, numéro) d'une version du graphe local.
    pub(super) fn point_of(&self, gid: &GroupId, v: Option<VersionId>) -> Option<VersionPoint> {
        let id = v?;
        self.with_group(gid, |g| g.graph().get(&id).map(|x| x.header.point())).ok().flatten()
    }

    pub(super) fn session_marker_path(&self, gid: &GroupId) -> PathBuf {
        self.server_dir(gid).join(SESSION_MARKER)
    }

    /// Écrit (ou met à jour) le marqueur de session. `base` : la version dont part la partie, puis chaque point de reprise.
    /// L'heure de début de la partie est conservée d'une écriture à l'autre.
    pub(super) fn write_session_marker(&self, gid: &GroupId, base: Option<(VersionId, u64)>) -> std::io::Result<()> {
        let path = self.session_marker_path(gid);
        let started_at = std::fs::read(&path)
            .ok()
            .and_then(|b| serde_json::from_slice::<SessionMarker>(&b).ok())
            .map_or_else(now_secs, |m| m.started_at);
        let m = SessionMarker { base: base.map(|b| b.0.to_hex()), base_number: base.map(|b| b.1), started_at };
        write_atomic(&path, &serde_json::to_vec(&m).unwrap_or_default())
    }

    /// Le monde de la partie est publié (ou n'a rien à publier) : le marqueur n'a plus lieu d'être.
    pub(super) fn clear_session_marker(&self, gid: &GroupId) {
        let _ = std::fs::remove_file(self.session_marker_path(gid));
    }

    /// Le dernier serveur de ce groupe sur ce PC s'est-il arrêté sans que son monde soit publié ?
    pub fn has_session_marker(&self, gid: &GroupId) -> bool {
        self.session_marker_path(gid).exists()
    }
}
