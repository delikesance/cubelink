//! Préparation du monde et démarrage du serveur dédié.

use super::*;

impl HearthRuntime {
    /// Prépare le monde du groupe pour un serveur : la tête matérialisée dans `server/world`. Un nouveau groupe sans
    /// version n'a rien à écrire (le serveur crée le monde).
    pub async fn prepare_world(self: &Arc<Self>, gid: GroupId, head: Option<&SignedVersion>) -> Result<(), String> {
        // Une partie qui ne s'est pas terminée proprement a laissé du jeu non publié dans `server/world` : on le met de côté
        // avant tout, que la tête ait changé ou non. Rien n'est écrasé ni publié sans l'accord de l'hôte (§ 7.5).
        self.shelve_unpublished_world(gid).await?;
        let Some(h) = head else { return Ok(()) };
        let dest = self.server_dir(&gid).join("world");
        if self.materialized(&gid) == Some(h.id()) && dest.join("level.dat").is_file() {
            return Ok(());
        }
        if let Err(e) = self.fetch_version_user(gid, h, None).await {
            // Le contenu de la tête n'est chez personne de joignable (par exemple son auteur s'est éteint avant l'envoi) :
            // l'écran propose d'attendre ou de repartir de la dernière version complète.
            return Err(if self.is_unserved_after_probe(&gid, h, &e).await {
                self.head_unavailable_error(&gid, h)
            } else {
                e
            });
        }
        let world = self.world()?;
        world.materialize(&h.header.collection, &dest).await.map_err(|e| e.to_string())?;
        self.set_materialized(&gid, Some(h.id()));
        Ok(())
    }

    /// « Exporter en monde solo » (docs/hearth.md § 8) : écrit le monde d'une version du groupe dans `saves_dir`, sous le nom
    /// « <groupe> (export du groupe) » (suivi de 2, 3… si ce nom est pris : un monde existant n'est jamais remplacé), puis
    /// remet le joueur `player_uuid` dans `Data.Player` pour qu'il le retrouve en solo. On lit le magasin de versions, pas
    /// `server/world` : l'export marche pendant qu'une partie tourne (il donne alors la dernière version publiée) et ne
    /// touche ni au serveur ni à la version matérialisée.
    ///
    /// `version` : une version précise, qui doit être complète sur ce PC (comme `HearthVersion.available` : une version dont le
    /// contenu a été libéré n'est plus protégée dans le magasin, même si ses blobs y traînent encore un moment). Sans elle : la version actuelle, ou, si son contenu
    /// n'est pas ici, la dernière version complète (`fallback`). Une fourche demande de choisir.
    pub async fn export_solo(
        self: &Arc<Self>,
        gid: GroupId,
        version: Option<VersionId>,
        saves_dir: &Path,
        player_uuid: Option<String>,
    ) -> Result<HearthExport, String> {
        let st = self.require_state(&gid)?;
        let (v, fallback) = match version {
            Some(id) => {
                let v = self.version(&gid, &id).ok_or("cette version n'existe plus")?;
                if !self.world_complete_now(&v).await {
                    return Err(format!(
                        "Le contenu de la version {} n'est plus sur ce PC : elle ne peut pas être exportée.",
                        v.header.number
                    ));
                }
                (v, false)
            }
            None => {
                if self.is_fork(&gid) {
                    return Err("Deux versions du monde existent : choisis laquelle exporter depuis l'historique, ou garde l'une d'elles.".into());
                }
                let head = self.head(&gid).ok_or("ce groupe n'a pas encore de monde à exporter")?;
                if self.world_complete_now(&head).await {
                    (head, false)
                } else {
                    let prev = self
                        .complete_head(&gid)
                        .ok_or("aucune version de ce monde n'est complète sur ce PC : il faut d'abord la recevoir")?;
                    (prev, true)
                }
            }
        };
        let world = self.world()?;
        std::fs::create_dir_all(saves_dir).map_err(|e| format!("le dossier des mondes est inaccessible : {e}"))?;
        let base = export_folder_base(&st.name);
        let mut world_name = base.clone();
        for n in 2..1000 {
            if saves_dir.join(&world_name).exists() {
                world_name = format!("{base} {n}");
            } else {
                break;
            }
        }
        let dest = saves_dir.join(&world_name);
        if dest.exists() {
            return Err("trop d'exports du même groupe : supprime les anciens depuis la liste des mondes du jeu".into());
        }
        // Le monde s'écrit dans un dossier caché voisin, puis prend son nom d'un coup : la liste des mondes du jeu ne voit
        // jamais un export à moitié écrit, et un monde existant n'est jamais remplacé (le renommage échoue s'il existe).
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default();
        let tmp = saves_dir.join(format!(".cubelink-export-{nonce:x}"));
        let done = async {
            world.materialize(&v.header.collection, &tmp).await.map_err(|e| e.to_string())?;
            let (t, name, uuid) =
                (tmp.clone(), world_name.clone(), player_uuid.as_deref().and_then(core_lib::hearth::nbt::dashed_uuid));
            let prepared = tokio::task::spawn_blocking(move || {
                // Le marqueur Hearth ferait refuser ce monde au partage solo (§ 6.4) : l'export est un monde ordinaire.
                let _ = std::fs::remove_file(t.join("cubelink-hearth.json"));
                core_lib::hearth::nbt::prepare_solo_world(&t, &name, uuid.as_deref())
            })
            .await
            .map_err(|_| "l'export a été interrompu".to_string())?
            .map_err(|e| format!("le monde exporté est illisible : {e:#}"))?;
            std::fs::rename(&tmp, &dest).map_err(|e| format!("impossible de créer le monde exporté : {e}"))?;
            Ok::<_, String>(prepared)
        }
        .await;
        match done {
            Ok(p) => {
                Ok(HearthExport { world_name, version_number: v.header.number, fallback, has_player: p.has_player })
            }
            Err(e) => {
                let _ = std::fs::remove_dir_all(&tmp);
                Err(e)
            }
        }
    }

    /// Installe et démarre le serveur dédié du groupe. `base` : la version dont part la partie.
    pub async fn start_server(
        self: &Arc<Self>,
        gid: GroupId,
        p: HostParams,
        base: Option<(VersionId, u64)>,
    ) -> Result<Arc<ActiveHost>, String> {
        if let Some(a) = self.any_active() {
            return Err(if a.group == gid {
                "le serveur de ce groupe tourne déjà".into()
            } else {
                "un autre serveur de groupe tourne déjà sur ce PC".to_string()
            });
        }
        let players: Arc<Mutex<BTreeSet<String>>> = Arc::default();
        let ever_joined = Arc::new(AtomicBool::new(false));
        let played = Arc::new(AtomicBool::new(false));
        let (pl, ej, pc, rt) = (players.clone(), ever_joined.clone(), played.clone(), self.clone());
        let on_line: LineSink = Arc::new(move |line| {
            if let Some((joined, name)) = parse_player_event(line) {
                {
                    let mut set = lock(&pl);
                    if joined {
                        ej.store(true, Ordering::SeqCst);
                        pc.store(true, Ordering::SeqCst);
                        set.insert(name);
                    } else {
                        set.remove(&name);
                    }
                }
                rt.emit_state();
            }
        });
        let spec = ServerSpec {
            dir: self.server_dir(&gid),
            minecraft: p.minecraft,
            loader: p.loader,
            mods_src: p.mods_src,
            java_root: p.java_root,
            java_override: p.java_override,
            jar_cache: self.jar_cache(),
            ram_mb: p.ram_mb,
            accept_eula: self.eula_accepted(),
            on_line,
            progress: Arc::new(|_| {}),
        };
        let runner = lock(&self.runner).clone();
        let server = runner.start(spec).await?;
        // Le bail annoncé en préparation devient le bail du serveur prêt (même partie : `seq` continue).
        let starting = self.take_starting_entry(&gid);
        if starting.as_ref().is_some_and(|e| e.fenced.load(Ordering::SeqCst)) {
            // Exclu après une veille pendant la préparation : un autre bail ou une version plus récente existe.
            server.stop(Duration::from_secs(20)).await;
            self.emit_state();
            return Err("Un autre membre a pris la main pendant la veille de ce PC : le serveur n'est pas lancé. Réessaie dans un instant.".into());
        }
        if self.state(&gid).is_none() {
            // Groupe supprimé pendant la préparation : pas de serveur orphelin.
            server.stop(Duration::from_secs(20)).await;
            return Err("Le groupe a été supprimé pendant le démarrage du serveur.".into());
        }
        // Dès ici le monde peut contenir du jeu non publié : le marqueur le dit jusqu'à la publication (§ 7.5).
        if let Err(e) = self.write_session_marker(&gid, base) {
            server.stop(Duration::from_secs(20)).await;
            self.emit_state();
            return Err(format!("Impossible de noter le début de la partie sur le disque : {e}"));
        }
        let lease = match starting {
            // Même partie (même `lease_id`, `seq` continue), signée de nouveau en phase `Ready`.
            Some(e) => self.resign(lock(&e.lease).ready()),
            None => self.new_signed_lease(gid, LeasePhase::Ready, base, new_lease_id()),
        };
        lock(&self.crashes).remove(&gid);
        let host = Arc::new(ActiveHost {
            group: gid,
            instance_id: p.instance_id,
            server,
            started: Instant::now(),
            tip: Mutex::new(base),
            lease: Mutex::new(lease),
            fence: Mutex::new(HostFence::new(&*self.clock())),
            fenced: AtomicBool::new(false),
            players,
            ever_joined,
            played_since_checkpoint: played,
            tasks: Mutex::new(Vec::new()),
            stopping: AtomicBool::new(false),
            crashed: Mutex::new(None),
        });
        lock(&self.active).insert(gid, host.clone());
        Ok(host)
    }
}

/// Nom du dossier d'un export : le nom du groupe sans caractère interdit dans un nom de dossier, suivi de « (export du groupe) ».
fn export_folder_base(group: &str) -> String {
    let clean: String =
        group.chars().map(|c| if c.is_control() || "/\\:*?\"<>|".contains(c) { '-' } else { c }).collect();
    let clean: String = clean.trim().trim_end_matches('.').chars().take(60).collect();
    let clean = clean.trim();
    if clean.is_empty() {
        "Monde du groupe (export du groupe)".to_string()
    } else {
        format!("{clean} (export du groupe)")
    }
}
