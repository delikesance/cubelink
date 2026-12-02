//! `InstanceStore` : lecture, création et mise à jour des instances sur disque.

use super::validate::{
    check_ram, slugify, validate_id, validate_java_path, validate_jvm_args, validate_name, validate_wrapper,
};
use super::*;

impl InstanceStore {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { root: dir.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Crée une instance de type `Own`.
    pub fn create(&self, name: &str, minecraft: &str, loader: LoaderSpec, ram_mb: u32) -> Result<Instance> {
        self.create_with_kind(name, minecraft, loader, ram_mb, InstanceKind::Own)
    }

    pub fn create_with_kind(
        &self,
        name: &str,
        minecraft: &str,
        loader: LoaderSpec,
        ram_mb: u32,
        kind: InstanceKind,
    ) -> Result<Instance> {
        let name = validate_name(name)?;
        check_ram(ram_mb)?;
        if minecraft.trim().is_empty() {
            return Err(Error::Invalid("version de Minecraft vide".into()));
        }
        fs::create_dir_all(&self.root)?;
        let base = slugify(&name);
        let mut n = 1u32;
        let id = loop {
            let candidate = if n == 1 { base.clone() } else { format!("{base}-{n}") };
            match fs::create_dir(self.root.join(&candidate)) {
                Ok(()) => break candidate,
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => n += 1,
                Err(e) => return Err(e.into()),
            }
        };
        let instance = Instance {
            id: id.clone(),
            name,
            minecraft: minecraft.trim().to_string(),
            loader,
            ram_mb,
            mod_count: 0,
            java_path: None,
            jvm_args: String::new(),
            wrapper: String::new(),
            art: None,
            pack: None,
        };
        let stored = StoredInstance { instance: instance.clone(), created_at: now_secs(), kind, custom: false };
        let res = fs::create_dir_all(self.root.join(&id).join(GAME_DIR))
            .map_err(Error::from)
            .and_then(|_| self.write_meta(&id, &stored));
        if let Err(e) = res {
            let _ = fs::remove_dir_all(self.root.join(&id));
            return Err(e);
        }
        Ok(instance)
    }

    /// Liste les instances valides. Les dossiers illisibles sont ignorés et journalisés.
    pub fn list(&self) -> Vec<Instance> {
        self.list_with_issues().0
    }

    /// Comme `list`, avec en plus les dossiers ignorés et la raison.
    pub fn list_with_issues(&self) -> (Vec<Instance>, Vec<SkippedInstance>) {
        let mut ok = Vec::new();
        let mut skipped = Vec::new();
        let Ok(entries) = fs::read_dir(&self.root) else {
            return (ok, skipped);
        };
        for entry in entries.flatten() {
            if !entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                continue;
            }
            let dir_name = entry.file_name().to_string_lossy().into_owned();
            match self.get(&dir_name) {
                Ok(i) => ok.push(i),
                Err(e) => {
                    tracing::warn!("instance ignorée ({dir_name}) : {e}");
                    skipped.push(SkippedInstance { dir_name, reason: e.to_string() });
                }
            }
        }
        ok.sort_by(|a, b| a.id.cmp(&b.id));
        skipped.sort_by(|a, b| a.dir_name.cmp(&b.dir_name));
        (ok, skipped)
    }

    pub fn get(&self, id: &str) -> Result<Instance> {
        let stored = self.read_meta(id)?;
        Ok(self.with_live_mod_count(id, stored.instance))
    }

    pub fn kind(&self, id: &str) -> Result<InstanceKind> {
        Ok(self.read_meta(id)?.kind)
    }

    /// Instance créée à la main (voir [`Self::mark_custom`]).
    pub fn is_custom(&self, id: &str) -> bool {
        self.read_meta(id).is_ok_and(|m| m.custom)
    }

    /// Marque l'instance comme créée à la main : la recherche automatique d'illustration l'ignore.
    pub fn mark_custom(&self, id: &str) -> Result<()> {
        let mut m = self.read_meta(id)?;
        m.custom = true;
        self.write_meta(id, &m)
    }

    pub fn created_at(&self, id: &str) -> Result<i64> {
        Ok(self.read_meta(id)?.created_at)
    }

    pub fn delete(&self, id: &str) -> Result<()> {
        validate_id(id)?;
        let path = self.root.join(id);
        let meta = fs::symlink_metadata(&path).map_err(|_| Error::NotFound(format!("instance {id}")))?;
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return Err(Error::Invalid(format!("{id} n'est pas un dossier d'instance")));
        }
        let root = fs::canonicalize(&self.root)?;
        let real = fs::canonicalize(&path)?;
        if real.parent() != Some(root.as_path()) {
            return Err(Error::Invalid(format!("{id} hors de la racine des instances")));
        }
        fs::remove_dir_all(&real)?;
        Ok(())
    }

    pub fn update_ram(&self, id: &str, mb: u32) -> Result<Instance> {
        check_ram(mb)?;
        let mut stored = self.read_meta(id)?;
        stored.instance.ram_mb = mb;
        self.write_meta(id, &stored)?;
        Ok(self.with_live_mod_count(id, stored.instance))
    }

    /// Met à jour nom, RAM, Java, arguments JVM et commande d'enrobage. `None` : champ inchangé ; pour `java_path`,
    /// `jvm_args` et `wrapper`, une chaîne vide efface la valeur. L'id (donc le dossier) ne change jamais.
    pub fn update(
        &self,
        id: &str,
        name: Option<&str>,
        ram_mb: Option<u32>,
        java_path: Option<&str>,
        jvm_args: Option<&str>,
        wrapper: Option<&str>,
    ) -> Result<Instance> {
        let mut stored = self.read_meta(id)?;
        // Tout est validé avant la moindre écriture.
        let name = name.map(validate_name).transpose()?;
        if let Some(mb) = ram_mb {
            check_ram(mb)?;
        }
        let java_path = java_path.map(validate_java_path).transpose()?;
        // Une valeur déjà enregistrée et renvoyée telle quelle (le tiroir renvoie toujours tous les champs) n'est pas
        // revalidée : un ancien guillemet mal fermé ne doit pas empêcher de changer le nom ou la mémoire.
        let jvm_args = jvm_args
            .map(|a| {
                if a.trim() == stored.instance.jvm_args {
                    Ok(stored.instance.jvm_args.clone())
                } else {
                    validate_jvm_args(a)
                }
            })
            .transpose()?;
        let wrapper = wrapper
            .map(|w| {
                if w.trim() == stored.instance.wrapper {
                    Ok(stored.instance.wrapper.clone())
                } else {
                    validate_wrapper(w)
                }
            })
            .transpose()?;
        if let Some(n) = name {
            stored.instance.name = n;
        }
        if let Some(mb) = ram_mb {
            stored.instance.ram_mb = mb;
        }
        if let Some(j) = java_path {
            stored.instance.java_path = (!j.is_empty()).then_some(j);
        }
        if let Some(a) = jvm_args {
            stored.instance.jvm_args = a;
        }
        if let Some(w) = wrapper {
            stored.instance.wrapper = w;
        }
        self.write_meta(id, &stored)?;
        Ok(self.with_live_mod_count(id, stored.instance))
    }

    /// Dossier de jeu (`<id>/minecraft`). L'id est validé ; le dossier peut ne pas exister.
    pub fn game_dir(&self, id: &str) -> Result<PathBuf> {
        validate_id(id)?;
        Ok(self.root.join(id).join(GAME_DIR))
    }

    /// Dossier des illustrations (`<id>/art`), à côté de `instance.json`. Le dossier peut ne pas exister.
    pub fn art_dir(&self, id: &str) -> Result<PathBuf> {
        validate_id(id)?;
        Ok(self.root.join(id).join(ART_DIR))
    }

    /// Remplace (ou efface) les métadonnées d'illustration. Les fichiers sont gérés par l'appelant.
    pub fn set_art(&self, id: &str, art: Option<InstanceArt>) -> Result<Instance> {
        let mut stored = self.read_meta(id)?;
        stored.instance.art = art;
        self.write_meta(id, &stored)?;
        Ok(self.with_live_mod_count(id, stored.instance))
    }

    /// Enregistre (ou efface) l'origine du modpack. Relit `instance.json` : les autres champs sont conservés.
    pub fn set_pack(&self, id: &str, pack: Option<PackOrigin>) -> Result<Instance> {
        let mut stored = self.read_meta(id)?;
        stored.instance.pack = pack;
        self.write_meta(id, &stored)?;
        Ok(self.with_live_mod_count(id, stored.instance))
    }

    /// Remplace le loader (mise à jour d'un modpack qui change la version du loader). Relit `instance.json`.
    pub fn set_loader(&self, id: &str, loader: LoaderSpec) -> Result<Instance> {
        let mut stored = self.read_meta(id)?;
        stored.instance.loader = loader;
        self.write_meta(id, &stored)?;
        Ok(self.with_live_mod_count(id, stored.instance))
    }

    /// Nombre de fichiers `.jar` dans `mods/`.
    pub fn mod_count(&self, id: &str) -> Result<u32> {
        let mods = self.game_dir(id)?.join("mods");
        Ok(count_jars(&mods))
    }

    fn with_live_mod_count(&self, id: &str, mut instance: Instance) -> Instance {
        instance.id = id.to_string();
        instance.mod_count = count_jars(&self.root.join(id).join(GAME_DIR).join("mods"));
        instance
    }

    pub(super) fn read_meta(&self, id: &str) -> Result<StoredInstance> {
        validate_id(id)?;
        let path = self.root.join(id).join(META_FILE);
        let bytes = match fs::read(&path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(Error::NotFound(format!("instance {id}")))
            }
            Err(e) => return Err(e.into()),
        };
        serde_json::from_slice(&bytes).map_err(|e| Error::Invalid(format!("instance.json de {id} corrompu : {e}")))
    }

    /// Écriture atomique : fichier temporaire, fsync, puis renommage.
    pub(super) fn write_meta(&self, id: &str, stored: &StoredInstance) -> Result<()> {
        let dir = self.root.join(id);
        let tmp = dir.join(META_TMP);
        let data = serde_json::to_vec_pretty(stored).map_err(|e| Error::Other(e.to_string()))?;
        let res = (|| -> std::io::Result<()> {
            let mut f = fs::File::create(&tmp)?;
            f.write_all(&data)?;
            f.sync_all()?;
            fs::rename(&tmp, dir.join(META_FILE))
        })();
        if let Err(e) = res {
            let _ = fs::remove_file(&tmp);
            return Err(e.into());
        }
        Ok(())
    }
}

pub(super) fn now_secs() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

pub(super) fn count_jars(mods: &Path) -> u32 {
    let Ok(entries) = fs::read_dir(mods) else { return 0 };
    entries
        .flatten()
        .filter(|e| {
            e.path().extension().is_some_and(|x| x.eq_ignore_ascii_case("jar"))
                && e.file_type().map(|t| t.is_file()).unwrap_or(false)
        })
        .count() as u32
}
