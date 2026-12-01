//! Correction des mods d'une instance : plan, application, annulation.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use core_lib::mod_check::ModCheck;
use core_lib::mod_fix;
use core_lib::mod_fix::{FixPlan, FixResult, PreparedFix};
use core_lib::providers::modrinth_dl::DlOptions;

use super::providers::providers;
use super::search::{uuid_like, ProgressEvent};
use crate::error::user_msg;
use crate::state::{lock, AppState};

/// Plans de correction des mods en mémoire : `plan_id` -> (instance, création, plan). Valables 10 minutes.
pub(super) const FIX_PLAN_TTL: std::time::Duration = std::time::Duration::from_secs(600);

pub(super) const FIX_STALE: &str = "La liste des mods a changé, relance la correction.";

pub(super) type FixPlans = Mutex<HashMap<String, (String, std::time::Instant, PreparedFix)>>;

pub(super) fn fix_plans() -> &'static FixPlans {
    pub(super) static PLANS: OnceLock<FixPlans> = OnceLock::new();
    PLANS.get_or_init(Default::default)
}

impl AppState {
    pub(super) fn emit_fix_progress(&self, done: u32, total: u32, label: &str) {
        self.emit_event("mods-fix://progress", &ProgressEvent { done, total, label });
    }

    /// Calcule (sans rien modifier dans l'instance) les corrections des problèmes de mods.
    pub async fn mods_fix_plan(&self, instance_id: &str) -> Result<FixPlan, String> {
        let (inst, dir) = self.instance_game_dir(instance_id)?;
        self.ensure_not_running(instance_id)?;
        let p = providers();
        let dl = DlOptions::default();
        let cb = |d: u32, t: u32, l: &str| self.emit_fix_progress(d, t, l);
        let mut prep =
            mod_fix::plan(&p, &inst.minecraft, inst.loader.loader, &dir, &self.paths.store, &self.store, &dl, &cb)
                .await
                .map_err(|e| user_msg(&e))?;
        let plan_id = format!("fix-{}", uuid_like());
        prep.plan.plan_id = plan_id.clone();
        let plan = prep.plan.clone();
        let mut plans = lock(fix_plans());
        plans.retain(|_, (_, at, _)| at.elapsed() < FIX_PLAN_TTL);
        plans.insert(plan_id, (instance_id.to_string(), std::time::Instant::now(), prep));
        Ok(plan)
    }

    /// Applique les actions choisies d'un plan encore valable.
    pub async fn mods_fix_apply(
        &self,
        instance_id: &str,
        plan_id: &str,
        action_ids: Vec<String>,
    ) -> Result<FixResult, String> {
        let (inst, dir) = self.instance_game_dir(instance_id)?;
        self.ensure_not_running(instance_id)?;
        let prep = {
            let mut plans = lock(fix_plans());
            plans.retain(|_, (_, at, _)| at.elapsed() < FIX_PLAN_TTL);
            match plans.get(plan_id) {
                Some((iid, _, prep)) if iid == instance_id => prep.clone(),
                _ => return Err(FIX_STALE.into()),
            }
        };
        if mod_fix::mods_fingerprint(&dir) != prep.fingerprint {
            lock(fix_plans()).remove(plan_id);
            return Err(FIX_STALE.into());
        }
        let cb = |d: u32, t: u32, l: &str| self.emit_fix_progress(d, t, l);
        let res = mod_fix::apply(
            &prep,
            &action_ids,
            &dir,
            &self.paths.store,
            &self.store,
            &inst.minecraft,
            inst.loader.loader,
            &cb,
        )
        .map_err(|e| user_msg(&e))?;
        lock(fix_plans()).remove(plan_id);
        Ok(res)
    }

    /// Annule une correction : remet les jars sauvegardés et retire ceux ajoutés.
    pub async fn mods_fix_undo(&self, instance_id: &str, backup_id: &str) -> Result<ModCheck, String> {
        let (inst, dir) = self.instance_game_dir(instance_id)?;
        self.ensure_not_running(instance_id)?;
        mod_fix::undo(&dir, backup_id, &self.store, &inst.minecraft, inst.loader.loader).map_err(|e| user_msg(&e))
    }
}
