//! Commandes `settings_get` / `settings_set` : fichier JSON dans le dossier de données.

use std::path::Path;
use std::sync::Arc;

use core_lib::instance::{MAX_RAM_MB, MIN_RAM_MB, RAM_AUTO};
use core_lib::types::{Settings, TrustLevel};
use tauri::State;

use crate::state::{default_settings, lock, AppState};

/// Charge les réglages ; fichier absent ou qui n'est pas un objet JSON : valeurs par défaut.
///
/// Sinon on répare champ par champ : un champ illisible ou invalide revient à sa valeur par défaut, tous les autres
/// réglages sont gardés (découverte, démarrage avec la session, relais...). L'état du disque (JDK disparu, disque
/// externe débranché) ne compte pas comme une erreur de réglage : le chemin Java est simplement ignoré. Rien n'est
/// réécrit au chargement : le fichier d'origine reste intact jusqu'au prochain `settings_set`.
pub fn load_settings(path: &Path) -> Settings {
    let Some(raw) = std::fs::read(path).ok().and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok()) else {
        return default_settings();
    };
    let Some(obj) = raw.as_object() else { return default_settings() };
    let (mut s, warnings) = sanitize(overlay_on_defaults(obj), crate::test_hooks::hooks().test_mode);
    for w in warnings {
        eprintln!("[Cubelink] réglages : {w}");
    }
    // Les défauts portent `ram_auto_migrated: true` : l'absence de la clé dans le fichier veut dire « pas encore migré ».
    if !obj.contains_key("ram_auto_migrated") {
        s.ram_auto_migrated = false;
    }
    migrate_ram(s)
}

/// Part des valeurs par défaut et superpose les clés du fichier une à une ; une clé de mauvais type est ignorée.
fn overlay_on_defaults(obj: &serde_json::Map<String, serde_json::Value>) -> Settings {
    let mut cur = match serde_json::to_value(default_settings()) {
        Ok(serde_json::Value::Object(m)) => m,
        _ => return default_settings(),
    };
    for (k, v) in obj {
        if !cur.contains_key(k) {
            continue;
        }
        let old = cur.insert(k.clone(), v.clone());
        if serde_json::from_value::<Settings>(serde_json::Value::Object(cur.clone())).is_err() {
            eprintln!("[Cubelink] réglages : valeur illisible pour « {k} », défaut utilisé");
            if let Some(o) = old {
                cur.insert(k.clone(), o);
            }
        }
    }
    serde_json::from_value(serde_json::Value::Object(cur)).unwrap_or_else(|_| default_settings())
}

/// Corrige les champs structurellement invalides en gardant le reste. Ne regarde pas le disque.
fn sanitize(mut s: Settings, test_mode: bool) -> (Settings, Vec<String>) {
    let d = default_settings();
    let mut w = Vec::new();
    if !lang_ok(&s.language) {
        w.push("langue invalide, défaut utilisé".to_string());
        s.language = d.language;
    }
    if s.default_ram_mb != RAM_AUTO && !(MIN_RAM_MB..=MAX_RAM_MB).contains(&s.default_ram_mb) {
        w.push(format!("mémoire hors bornes ({} Mo), défaut utilisé", s.default_ram_mb));
        s.default_ram_mb = d.default_ram_mb;
    }
    if crate::hotkey::validate_hotkey(&s.overlay_hotkey).is_err() {
        w.push("raccourci invalide, défaut utilisé".to_string());
        s.overlay_hotkey = d.overlay_hotkey;
    }
    if let Some(j) = &s.java_path {
        let p = Path::new(j);
        if java_path_name_err(p, test_mode).is_some() {
            w.push(format!("java_path invalide, ignoré ({j})"));
            s.java_path = None;
        } else if !p.is_file() {
            w.push(format!("java_path introuvable, ignoré ({j})"));
            s.java_path = None;
        }
    }
    (s, w)
}

fn lang_ok(l: &str) -> bool {
    !l.is_empty() && l.len() <= 16 && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

fn java_path_name_err(p: &Path, test_mode: bool) -> Option<&'static str> {
    let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("").to_ascii_lowercase();
    (!crate::test_hooks::java_name_ok(&name, test_mode)).then_some("le chemin Java doit désigner un exécutable java")
}

/// Une seule fois : l'ancienne valeur d'usine (4096 Mo) devient « Automatique ». Les autres valeurs, choisies à la main,
/// sont gardées. Le drapeau est enregistré au prochain `settings_set` ; d'ici là, le calcul se refait à l'identique à
/// chaque chargement. Un 4096 choisi ensuite à la main (drapeau vrai) reste manuel.
fn migrate_ram(mut s: Settings) -> Settings {
    if !s.ram_auto_migrated {
        if s.default_ram_mb == 4096 {
            s.default_ram_mb = RAM_AUTO;
        }
        s.ram_auto_migrated = true;
    }
    s
}

/// Mémoire physique de l'ordinateur en Mo, `None` si elle est illisible : Paramètres affiche « Automatique (≈ X Go sur
/// ce PC) » et prévient quand une valeur manuelle dépasse 75 % de cette mémoire.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub fn system_ram_mb() -> Option<u32> {
    core_lib::sysmem::physical_ram_mb().map(|mb| mb.min(u64::from(u32::MAX)) as u32)
}

pub fn validate(s: &Settings) -> Result<(), String> {
    validate_with(s, crate::test_hooks::hooks().test_mode)
}

/// Validation à l'enregistrement : règles structurelles puis existence du fichier Java sur le disque.
/// `test_mode` : accepte aussi `fake-java.cmd` / `fake-java.sh`.
pub fn validate_with(s: &Settings, test_mode: bool) -> Result<(), String> {
    if !lang_ok(&s.language) {
        return Err("langue invalide".into());
    }
    if s.default_ram_mb != RAM_AUTO && !(MIN_RAM_MB..=MAX_RAM_MB).contains(&s.default_ram_mb) {
        return Err(format!(
            "la mémoire doit être « Automatique » (0) ou comprise entre {MIN_RAM_MB} et {MAX_RAM_MB} Mo"
        ));
    }
    crate::hotkey::validate_hotkey(&s.overlay_hotkey)?;
    if let Some(j) = &s.java_path {
        let p = Path::new(j);
        if let Some(e) = java_path_name_err(p, test_mode) {
            return Err(e.into());
        }
        if !p.is_file() {
            return Err("l'exécutable Java indiqué est introuvable".into());
        }
    }
    Ok(())
}

fn write_atomic(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, data)?;
    std::fs::rename(&tmp, path)
}

impl AppState {
    pub fn settings_get(&self) -> Settings {
        lock(&self.settings).clone()
    }

    pub fn settings_set(&self, new: Settings) -> Result<Settings, String> {
        validate(&new)?;
        let data = serde_json::to_vec_pretty(&new).map_err(|_| "réglages non sérialisables".to_string())?;
        write_atomic(&self.paths.settings_file, &data)
            .map_err(|_| "impossible d'enregistrer les réglages".to_string())?;
        *lock(&self.settings) = new.clone();
        // Pris en compte au prochain lancement : un jeu deja ouvert dans la fenetre du launcher y reste.
        self.stage.set_wanted(new.embedded_game);
        Ok(new)
    }
}

/// Réglages.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub fn settings_get(state: State<'_, Arc<AppState>>) -> Result<Settings, String> {
    Ok(state.settings_get())
}

/// Entrée de `settings_set` : les champs de `Settings` ; les plus récents sont facultatifs (absents : valeur actuelle gardée).
#[derive(Debug, Clone, serde::Deserialize, specta::Type)]
pub struct SettingsInput {
    pub language: String,
    pub default_ram_mb: u32,
    #[serde(default)]
    pub java_path: Option<String>,
    pub trust_default: TrustLevel,
    pub close_on_launch: bool,
    #[serde(default)]
    pub share_mods: Option<bool>,
    #[serde(default)]
    pub lan_auto: Option<bool>,
    #[serde(default)]
    pub overlay_enabled: Option<bool>,
    #[serde(default)]
    pub overlay_hotkey: Option<String>,
    #[serde(default)]
    pub embedded_game: Option<bool>,
    #[serde(default)]
    pub start_with_os: Option<bool>,
    #[serde(default)]
    pub open_to_all_friends: Option<bool>,
}

/// Le front envoie les réglages dans `{ settings }`.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub fn settings_set(
    state: State<'_, Arc<AppState>>,
    settings: SettingsInput,
    app: tauri::AppHandle,
) -> Result<Settings, String> {
    let i = settings;
    let cur = state.settings_get();
    let saved = state.settings_set(Settings {
        language: i.language,
        default_ram_mb: i.default_ram_mb,
        java_path: i.java_path.filter(|j| !j.trim().is_empty()),
        trust_default: i.trust_default,
        close_on_launch: i.close_on_launch,
        share_mods: i.share_mods.unwrap_or(cur.share_mods),
        lan_auto: i.lan_auto.unwrap_or(cur.lan_auto),
        overlay_enabled: i.overlay_enabled.unwrap_or(cur.overlay_enabled),
        overlay_hotkey: i.overlay_hotkey.map(|h| h.trim().to_string()).unwrap_or(cur.overlay_hotkey),
        embedded_game: i.embedded_game.unwrap_or(cur.embedded_game),
        start_with_os: i.start_with_os.unwrap_or(cur.start_with_os),
        open_to_all_friends: i.open_to_all_friends.unwrap_or(cur.open_to_all_friends),
        ram_auto_migrated: cur.ram_auto_migrated,
    })?;
    crate::hotkey::apply_settings(&app);
    crate::background::apply_autostart(&app);
    Ok(saved)
}

/// Un objet du cache plus récent que ça n'est jamais supprimé : entre son téléchargement et son placement dans une
/// instance, il n'est pas encore lié et ne doit pas disparaître sous un téléchargement en cours.
const CACHE_MIN_AGE: std::time::Duration = std::time::Duration::from_secs(15 * 60);

/// Remet `cache_busy` à faux quand le vidage se termine, quelle que soit la sortie.
struct CacheBusy<'a>(&'a std::sync::atomic::AtomicBool);

impl Drop for CacheBusy<'_> {
    fn drop(&mut self) {
        self.0.store(false, std::sync::atomic::Ordering::SeqCst);
    }
}

impl AppState {
    fn cache_run(
        &self,
        dry_run: bool,
        min_age: std::time::Duration,
    ) -> Result<core_lib::store::purge::PurgeReport, String> {
        let roots = [self.paths.instances.clone()];
        let opts = core_lib::store::purge::PurgeOptions { dry_run, min_age };
        core_lib::store::purge::purge_unused(&self.paths.store, &self.store, &roots, &opts)
            .map_err(|e| crate::error::user_msg(&e))
    }

    /// Octets que « Vider le cache » libérerait réellement (objets qu'aucune instance n'utilise). Ne supprime rien.
    pub fn cache_size(&self) -> Result<u64, String> {
        Ok(self.cache_run(true, CACHE_MIN_AGE)?.bytes_freed)
    }

    /// Vide le cache (objets qu'aucune instance n'utilise) ; renvoie les octets libérés.
    pub fn cache_clear(&self) -> Result<u64, String> {
        self.cache_clear_aged(CACHE_MIN_AGE)
    }

    fn cache_clear_aged(&self, min_age: std::time::Duration) -> Result<u64, String> {
        use std::sync::atomic::Ordering;
        if lock(&self.game).is_some() || lock(&self.join).is_some() {
            return Err(
                "Une installation, un transfert ou une partie est en cours. Réessaie quand c'est terminé.".into()
            );
        }
        if self.cache_busy.compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst).is_err() {
            return Err("Le cache est déjà en train d'être vidé.".into());
        }
        let _busy = CacheBusy(&self.cache_busy);
        let rep = self.cache_run(false, min_age)?;
        if rep.bytes_freed == 0 && !rep.errors.is_empty() {
            tracing::warn!("vidage du cache : {}", rep.errors.join(" ; "));
            return Err(
                "Impossible de vider le cache : certains fichiers sont utilisés. Ferme le jeu et réessaie.".into()
            );
        }
        if !rep.errors.is_empty() {
            tracing::warn!("vidage du cache : {}", rep.errors.join(" ; "));
        }
        tracing::info!("cache vidé : {} objets, {} octets", rep.removed.len(), rep.bytes_freed);
        Ok(rep.bytes_freed)
    }
}

/// Taille du cache de mods que « Vider le cache » libérerait (octets) : fichiers du cache qu'aucune instance n'utilise, de plus de 15 min.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn cache_size(state: State<'_, Arc<AppState>>) -> Result<u64, String> {
    let st = state.inner().clone();
    tokio::task::spawn_blocking(move || st.cache_size())
        .await
        .map_err(|_| "Le calcul de la taille du cache a échoué.".to_string())?
}

/// Vide le cache de mods (fichiers qu'aucune instance n'utilise, de plus de 15 min) ; renvoie les octets libérés. Erreur lisible pendant un lancement, un transfert ou un autre vidage.
#[tauri::command(rename_all = "snake_case")]
#[specta::specta(rename_all = "snake_case")]
pub async fn cache_clear(state: State<'_, Arc<AppState>>) -> Result<u64, String> {
    let st = state.inner().clone();
    tokio::task::spawn_blocking(move || st.cache_clear())
        .await
        .map_err(|_| "Le vidage du cache a échoué.".to_string())?
}

#[cfg(test)]
mod tests;
