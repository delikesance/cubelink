//! Lecture et validation des deux packs : tout ce qu'il faut pour planifier.

use super::*;

/// Les deux packs lus et validés : tout ce qu'il faut pour planifier, sans avoir rien téléchargé ni modifié.
pub(in crate::modpack_update) struct Prepared {
    pub(in crate::modpack_update) old_state: State,
    pub(in crate::modpack_update) new_state: State,
    pub(in crate::modpack_update) new_idx: MrpackIndex,
    pub(in crate::modpack_update) new_zip: ZipArchive<std::fs::File>,
    pub(in crate::modpack_update) new_over: Vec<OverrideEntry>,
    /// Options propres au format du nouveau pack (CurseForge : CDN autorisés), à la place de celles de l'appelant.
    pub(in crate::modpack_update) opts: Option<ImportOptions>,
    /// Mods du nouveau pack que la source n'a pas pu décrire (libellé, projet) : leur ancienne version reste en place.
    pub(in crate::modpack_update) unresolved: Vec<(String, Provenance)>,
}

/// Nouveau pack lu et validé (index, archive, overrides et contenu effectif), sans rien avoir téléchargé.
pub(in crate::modpack_update) struct NewPack {
    pub(in crate::modpack_update) idx: MrpackIndex,
    pub(in crate::modpack_update) zip: ZipArchive<std::fs::File>,
    pub(in crate::modpack_update) over: Vec<OverrideEntry>,
    pub(in crate::modpack_update) state: State,
}

/// Lit un `.mrpack` : index (URL vérifiées), overrides et leurs empreintes.
pub(in crate::modpack_update) fn read_mrpack(path: &Path, opts: &ImportOptions) -> Result<NewPack> {
    let mut zip = mrpack::open_zip(path)?;
    let idx = mrpack::parse_index(path)?;
    for f in &idx.files {
        for u in &f.downloads {
            mrpack::check_url(u, opts)?;
        }
    }
    let over = mrpack::plan_overrides(&mut zip, opts, &Layout::mrpack())?;
    let hashes = hash_overrides(&mut zip, &over)?;
    let state = state_of(&idx, &over, &hashes);
    Ok(NewPack { idx, zip, over, state })
}

/// Refuse une version d'un autre projet, ou qui change la version de Minecraft ou le loader.
pub(in crate::modpack_update) fn check_compatible(
    inst: &Instance,
    new_idx: &MrpackIndex,
    new_origin: &PackOrigin,
) -> Result<()> {
    let Some(current) = inst.pack.as_ref() else {
        return Err(invalid("cette instance n'a pas d'origine de modpack connue : la mise à jour n'est pas possible"));
    };
    if new_origin.source != current.source || new_origin.project_id != current.project_id {
        return Err(invalid("cette version n'appartient pas au modpack installé"));
    }
    if new_idx.minecraft != inst.minecraft || new_idx.loader.loader != inst.loader.loader {
        return Err(invalid(
            "cette version change la version de Minecraft ou le loader : installe-la comme nouvelle instance pour garder tes mondes et tes mods",
        ));
    }
    Ok(())
}

/// Assemble l'ancien état et le nouveau pack, après les contrôles de compatibilité.
pub(in crate::modpack_update) fn assemble(
    inst: &Instance,
    old_state: State,
    new: NewPack,
    new_origin: &PackOrigin,
) -> Result<Prepared> {
    check_compatible(inst, &new.idx, new_origin)?;
    Ok(Prepared {
        old_state,
        new_state: new.state,
        new_idx: new.idx,
        new_zip: new.zip,
        new_over: new.over,
        opts: None,
        unresolved: Vec::new(),
    })
}

/// Modrinth : ancien état = `recorded` (relevé de l'instance) s'il est fourni, sinon lu dans `old_pack`.
pub(in crate::modpack_update) fn prepare_modrinth(
    inst: &Instance,
    recorded: Option<State>,
    old_pack: Option<&Path>,
    new_pack: &Path,
    new_origin: &PackOrigin,
    opts: &ImportOptions,
) -> Result<Prepared> {
    let old_state = match (recorded, old_pack) {
        (Some(s), _) => s,
        (None, Some(old)) => read_mrpack(old, opts)?.state,
        (None, None) => return Err(invalid("version installée du modpack nécessaire pour comparer")),
    };
    assemble(inst, old_state, read_mrpack(new_pack, opts)?, new_origin)
}

/// Modrinth, ancien pack lu sur le disque (forme historique, utilisée par les tests).
#[cfg(test)]
pub(in crate::modpack_update) fn prepare(
    inst: &Instance,
    old_pack: &Path,
    new_pack: &Path,
    new_origin: &PackOrigin,
    opts: &ImportOptions,
) -> Result<Prepared> {
    prepare_modrinth(inst, None, Some(old_pack), new_pack, new_origin, opts)
}
