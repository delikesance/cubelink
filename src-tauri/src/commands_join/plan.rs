//! Plan du « Rejoindre » : ami connu, manifeste de l'hôte, consentement aux mods inconnus.

use core_lib::types::TrustLevel;
use p2p_lib::transfer::plan::{compute_plan, to_join_summary, DiskCache, Plan};

use super::types::{join_warnings, JoinPlan, PackSource, PendingConsent};
use crate::error::{sanitize, user_msg};
use crate::p2p_backend::HostManifest;
use crate::state::{lock, AppState};

/// Script KubeJS, exécuté par le jeu.
pub(super) fn is_script(path: &str) -> bool {
    path.starts_with("kubejs/") && path.to_ascii_lowercase().ends_with(".js")
}

impl AppState {
    pub(crate) fn check_friend(&self, key: &str) -> Result<(), String> {
        let known = key.len() == 64 && self.friends.is_friend(key).map_err(|e| user_msg(&e))?;
        if known {
            Ok(())
        } else {
            Err("cet ami est inconnu".into())
        }
    }

    /// L'ami a le réglage « Installer ses mods sans me demander ». Une erreur de lecture vaut « demander ».
    pub(super) fn friend_trusts_mods(&self, key: &str) -> bool {
        matches!(self.friends.get_friend(key), Ok(Some(f)) if f.trust == TrustLevel::Always)
    }

    pub(super) async fn host_plan(&self, src: &PackSource) -> Result<(HostManifest, Plan), String> {
        let hm = match src {
            PackSource::Friend(k) => self.backend().fetch_manifest(k.clone()).await,
            PackSource::Member { key, group, .. } => self.backend().fetch_group_manifest(key.clone(), *group).await,
        }
        .map_err(|e| sanitize(&e))?;
        if let PackSource::Member { label, pin, .. } = src {
            if core_lib::manifest::pack_pin_hash(&hm.manifest) != *pin {
                return Err(format!("{label} n'a pas le même modpack que le groupe : une mise à jour du modpack est peut-être en attente."));
            }
        }
        let plan = compute_plan(&hm.manifest, &DiskCache { index: &self.store, root: &self.paths.store })
            .map_err(|e| user_msg(&e))?;
        Ok((hm, plan))
    }

    pub async fn join_plan(&self, friend_public_key: &str) -> Result<JoinPlan, String> {
        self.check_friend(friend_public_key)?;
        self.plan_for(&PackSource::Friend(friend_public_key.to_string())).await
    }

    /// Plan du transfert depuis `src` : ce qui sera reçu, et ce qui demande l'accord (retenu pour `start_transfer`).
    pub(crate) async fn plan_for(&self, src: &PackSource) -> Result<JoinPlan, String> {
        let friend_public_key = src.key();
        let (hm, plan) = self.host_plan(src).await?;
        let (cached, to_receive, to_receive_bytes) = to_join_summary(&plan);
        // Revendication de l'hôte (sha1 du manifeste), re-vérifiée à la réception puis localement
        // (`transfer://unknown_mods`, voir `run_join`). Échec réseau : liste vide + `unknown_unchecked`.
        let report = self.backend().find_unknown_from_manifest(hm.manifest.files.clone()).await;
        // Un jar non vérifié n'est pas présumé sûr : il demande l'accord comme un inconnu (un hôte qui omet les sha1 ne
        // contourne pas la case de confiance). De même pour les scripts KubeJS.
        let files = &hm.manifest.files;
        let scripts: Vec<String> = files.iter().filter(|f| is_script(&f.path)).map(|f| f.path.clone()).collect();
        let (mut unknown_mods, mut unknown_trusted) = self.trusted_mods.split(report.unknown, files);
        let (mut unknown_unchecked, t2) = self.trusted_mods.split(report.unchecked, files);
        let (unknown_scripts, t3) = self.trusted_mods.split(scripts, files);
        unknown_trusted.extend(t2);
        unknown_trusted.extend(t3);
        // Ami de confiance : ses jars inconnus ou non vérifiés ne demandent plus l'accord. Les scripts KubeJS (code exécuté
        // par le jeu) le demandent toujours, et les exécutables sont déjà refusés par la validation du manifeste.
        let mut unknown_friend_trusted = Vec::new();
        let mut friend_jars = Vec::new();
        if self.friend_trusts_mods(friend_public_key) {
            unknown_friend_trusted.append(&mut unknown_mods);
            unknown_friend_trusted.append(&mut unknown_unchecked);
            friend_jars =
                files.iter().filter(|f| unknown_friend_trusted.contains(&f.path)).map(|f| f.sha256.clone()).collect();
        }
        // Ce que l'utilisateur accepte en cochant la case : vérifié et enregistré au `join_start`.
        let needs: Vec<&String> = unknown_mods.iter().chain(&unknown_unchecked).chain(&unknown_scripts).collect();
        let needs_consent: Vec<String> =
            files.iter().filter(|f| needs.contains(&&f.path)).map(|f| f.sha256.clone()).collect();
        let manifest_hash = core_lib::manifest::manifest_hash(&hm.manifest);
        lock(&self.pending_trust)
            .insert(src.slot(), PendingConsent { manifest_hash: manifest_hash.clone(), needs_consent, friend_jars });
        // Espace libre du disque qui porte le magasin (les instances sont en général sur le même volume ; approximation
        // assumée). Mesure impossible : pas d'avertissement.
        let profile = self.active_profile_offline_read();
        // `df` (hors Windows) est un processus : mesure sur un thread dédié pour ne pas bloquer le runtime async.
        let store = self.paths.store.clone();
        let free = tokio::task::spawn_blocking(move || core_lib::disk::free_space_near(&store)).await.ok().flatten();
        let warnings = join_warnings(to_receive_bytes, free, profile.as_ref());
        Ok(JoinPlan {
            manifest: hm.manifest,
            manifest_hash,
            cached,
            to_receive,
            to_receive_bytes,
            unknown_mods,
            unknown_unchecked,
            unknown_scripts,
            unknown_trusted,
            unknown_friend_trusted,
            warnings,
        })
    }

    /// Vérifie, côté Rust, que `join_start` part sur le manifeste montré par le dernier `join_plan` (`manifest_hash`) et
    /// que l'utilisateur a donné son accord (`accept_unknown`) s'il y avait des fichiers à accepter. Enregistre l'accord.
    pub(super) fn check_consent(
        &self,
        src: &PackSource,
        hm: &HostManifest,
        manifest_hash: &str,
        accept_unknown: bool,
    ) -> Result<(), String> {
        let key = src.key();
        const CHANGED: &str =
            "La partie de ton ami a changé depuis l'affichage du plan : vérifie le nouveau plan avant de rejoindre.";
        let live = core_lib::manifest::manifest_hash(&hm.manifest);
        if !live.eq_ignore_ascii_case(manifest_hash) {
            return Err(CHANGED.into());
        }
        let pending = lock(&self.pending_trust).get(&src.slot()).cloned();
        let Some(pending) = pending.filter(|p| p.manifest_hash == live) else {
            return Err(CHANGED.into());
        };
        // La confiance de l'ami est relue ici, pas reprise du plan : retirée entre le plan et le départ, elle redemande l'accord.
        let friend_jars: &[String] = if self.friend_trusts_mods(key) { &[] } else { &pending.friend_jars };
        let needs: Vec<&str> = pending
            .needs_consent
            .iter()
            .chain(friend_jars)
            .map(String::as_str)
            .filter(|h| !self.trusted_mods.contains(h))
            .collect();
        if needs.is_empty() {
            return Ok(());
        }
        if !accept_unknown {
            return Err(
                "Des mods inconnus ou non vérifiés demandent ton accord : ouvre « Rejoindre » dans Cubelink pour les voir et les accepter."
                    .into(),
            );
        }
        self.trusted_mods.add_all(needs);
        Ok(())
    }
}
