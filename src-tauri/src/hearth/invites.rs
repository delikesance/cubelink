//! Invitations de groupe : création, envoi, acceptation.

use super::*;

impl HearthRuntime {
    pub(super) fn emit_invites(&self) {
        self.emit_json("hearth://invites", &self.invites());
    }

    pub fn invites(&self) -> Vec<HearthInvite> {
        let now = now_secs();
        let mut pending = lock(&self.invites);
        pending.retain(|i| now - i.received_at < INVITE_TTL_SECS);
        let list: Vec<HearthInvite> = pending
            .iter()
            .map(|i| HearthInvite {
                group_id: i.state.id.to_hex(),
                name: i.state.name.clone(),
                from: HearthMemberLite { public_key: key_hex(&i.from), name: self.name_of(&i.from), online: true },
                members: i.state.members.len() as u32,
                minecraft: i.state.pack.minecraft.clone(),
                loader: format!("{:?}", i.state.pack.loader.loader).to_lowercase(),
                received_at: i.received_at,
            })
            .collect();
        list
    }

    /// L'utilisateur accepte l'invitation : le groupe est créé ici avec la clé reçue.
    pub fn accept_invite(self: &Arc<Self>, gid: &GroupId) -> Result<(), String> {
        let inv = {
            let mut l = lock(&self.invites);
            l.retain(|i| now_secs() - i.received_at < INVITE_TTL_SECS);
            let i = l.iter().position(|i| i.state.id == *gid).ok_or("cette invitation n'existe plus")?;
            l.remove(i)
        };
        let group = self.store.import(&inv.ops, inv.key).map_err(|e| e.to_string())?;
        lock(&self.groups).insert(*gid, Arc::new(Mutex::new(group)));
        self.emit_invites();
        self.emit_state();
        let rt = self.clone();
        let (gid, from) = (*gid, inv.from);
        spawn(async move {
            rt.probe_group(gid).await;
            rt.sync_heads(gid, Some(from)).await;
        });
        Ok(())
    }

    pub fn dismiss_invite(&self, gid: &GroupId) {
        lock(&self.invites).retain(|i| i.state.id != *gid);
        self.emit_invites();
    }

    /// Crée le groupe (opération `Create` signée, clé de groupe aléatoire) et prévoit les invitations.
    pub fn create_group(
        self: &Arc<Self>,
        name: &str,
        pack: PackPin,
        others: &[PeerKey],
        instance_id: &str,
    ) -> Result<GroupId, String> {
        let gid = GroupId::random();
        let set: BTreeSet<PeerKey> = others.iter().copied().collect();
        let op = SignedOp::create(&*self.identity, gid, name, pack, &set).map_err(|e| e.to_string())?;
        let group = self.store.create(&op, GroupKey::random()).map_err(|e| e.to_string())?;
        lock(&self.groups).insert(gid, Arc::new(Mutex::new(group)));
        self.update_meta(&gid, |m| {
            m.instance_id = Some(instance_id.to_string());
            m.invite_pending = set.iter().map(key_hex).collect();
        });
        self.emit_state();
        Ok(gid)
    }

    /// Envoie les invitations qui n'ont pas encore été livrées (les amis hors ligne la recevront plus tard).
    pub async fn send_pending_invites(self: &Arc<Self>, gid: GroupId) -> Vec<PeerKey> {
        let pending: Vec<PeerKey> = self.meta_of(&gid).invite_pending.iter().filter_map(|k| parse_key(k)).collect();
        let mut failed = Vec::new();
        for k in pending {
            match tokio::time::timeout(Duration::from_secs(40), self.send_group_invite(gid, k)).await {
                Ok(Ok(())) => {
                    self.update_meta(&gid, |m| {
                        m.invite_pending.remove(&key_hex(&k));
                    });
                }
                _ => failed.push(k),
            }
        }
        failed
    }

    pub(super) async fn send_group_invite(&self, gid: GroupId, key: PeerKey) -> Result<(), String> {
        let (ops, gk) = self.with_group(&gid, |g| (g.ops().to_vec(), g.key().clone()))?;
        let conn = self.connect(&key).await?;
        conn.send_invite(&ops, &gk).await.map_err(|e| e.to_string())
    }
}
