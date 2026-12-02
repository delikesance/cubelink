//! Fichier des comptes : lecture, écriture atomique, publication, changement et retrait de compte.

use core_lib::auth::accounts::{AccountEntry, AccountStore, AccountsFile, AccountsState};
use core_lib::auth::offline;
use core_lib::auth::tokens::{FileKeyProvider, TokenStore};
use core_lib::types::{Error, Profile};

use super::clients::ACCOUNTS_LOCK;
use crate::error::user_msg;
use crate::state::{lock, AppState};

impl AppState {
    /// Ancien stockage à compte unique (lu uniquement pour la migration).
    pub(super) fn token_store(&self) -> TokenStore<FileKeyProvider> {
        TokenStore::new(&self.paths.tokens_file, FileKeyProvider::new(&self.paths.key_file))
    }

    pub(super) fn account_store(&self) -> AccountStore<FileKeyProvider> {
        AccountStore::new(&self.paths.accounts_file, FileKeyProvider::new(&self.paths.key_file))
    }

    /// Charge les comptes ; migre `tokens.bin` (compte unique) vers `accounts.bin` s'il n'y a pas encore de fichier
    /// de comptes, et ne supprime l'ancien fichier qu'après l'écriture réussie. `Err` : fichier illisible.
    pub(super) fn load_accounts(&self) -> Result<AccountsFile, Error> {
        let store = self.account_store();
        if let Some(f) = store.load()? {
            return Ok(f);
        }
        let legacy = self.token_store();
        match legacy.load() {
            Ok(Some(t)) => {
                let entry = AccountEntry::from_stored(t);
                let file = AccountsFile { active: Some(entry.id.clone()), accounts: vec![entry], ..Default::default() };
                store.save(&file)?;
                let _ = legacy.clear();
                Ok(file)
            }
            _ => Ok(AccountsFile::default()),
        }
    }

    /// Lecture sans réseau ; un fichier illisible équivaut à aucun compte (il sera remplacé à la prochaine écriture).
    pub(super) fn read_accounts(&self) -> AccountsFile {
        let _g = ACCOUNTS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        self.load_accounts().unwrap_or_else(|e| {
            tracing::warn!("comptes illisibles : {}", user_msg(&e));
            AccountsFile::default()
        })
    }

    /// Lecture-modification-écriture atomique des comptes. `f` renvoie `Err` pour annuler (rien n'est écrit).
    pub(super) fn update_accounts<R>(
        &self,
        f: impl FnOnce(&mut AccountsFile) -> Result<R, String>,
    ) -> Result<(R, AccountsFile), String> {
        let _g = ACCOUNTS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut file = self.load_accounts().unwrap_or_else(|e| {
            tracing::warn!("comptes illisibles, réinitialisés : {}", user_msg(&e));
            AccountsFile::default()
        });
        let r = f(&mut file)?;
        self.account_store().save(&file).map_err(|e| user_msg(&e))?;
        Ok((r, file))
    }

    /// Profil du compte actif sans réseau ni renouvellement : la mémoire, sinon le fichier des comptes (la mémoire reste
    /// vide tant que personne n'a demandé le statut après le démarrage).
    pub(crate) fn active_profile_offline_read(&self) -> Option<Profile> {
        lock(&self.profile).clone().or_else(|| self.read_accounts().active_entry().map(|e| e.profile.clone()))
    }

    /// Met le compte actif en mémoire et prévient l'interface (`auth://accounts`, et `auth://state` si le compte actif change).
    pub(super) fn publish(&self, file: &AccountsFile, active_changed: bool) {
        let p = file.active_profile();
        *lock(&self.profile) = p.clone();
        self.emit_event("auth://accounts", &file.state());
        if active_changed {
            self.emit_event("auth://state", &p);
        }
    }

    /// Liste des comptes et compte actif, sans réseau.
    pub fn auth_accounts(&self) -> AccountsState {
        self.read_accounts().state()
    }

    /// Change de compte actif (sans réseau ; le renouvellement éventuel se fait au besoin).
    pub fn auth_switch(&self, id: &str) -> Result<Profile, String> {
        let (before, file) = self.update_accounts(|f| {
            if f.get(id).is_none() {
                return Err("compte introuvable".to_string());
            }
            let before = f.active.clone();
            f.active = Some(id.to_string());
            Ok(before)
        })?;
        self.publish(&file, before.as_deref() != Some(id));
        file.active_profile().ok_or_else(|| "compte introuvable".to_string())
    }

    /// Retire un compte (sans erreur s'il n'existe pas) ; s'il était actif, le premier restant le devient.
    pub fn auth_remove(&self, id: &str) -> Result<(), String> {
        let ((removed, before), file) = self.update_accounts(|f| {
            let before = f.active.clone();
            Ok((f.remove(id), before))
        })?;
        if removed {
            self.publish(&file, before != file.active);
        }
        Ok(())
    }

    /// Ajoute un compte hors ligne libre (même pseudo = même compte) et le rend actif.
    pub fn auth_offline_login(&self, name: &str) -> Result<Profile, String> {
        let p = offline::offline_profile(name).map_err(|e| user_msg(&e))?;
        let entry = AccountEntry::offline(p.clone());
        let ((), file) = self.update_accounts(|f| {
            if f.get(&entry.id).is_none() {
                f.accounts.push(entry.clone());
            }
            f.active = Some(entry.id.clone());
            Ok(())
        })?;
        self.publish(&file, true);
        Ok(p)
    }

    /// Retire le compte actif (le premier restant devient actif).
    pub fn auth_logout(&self) -> Result<(), String> {
        *lock(&self.pending_login) = None;
        match self.read_accounts().active {
            Some(id) => self.auth_remove(&id),
            None => {
                self.publish(&AccountsFile::default(), true);
                Ok(())
            }
        }
    }
}
