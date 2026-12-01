//! Types des métadonnées d'un mod et d'un jar.

use crate::version_range::Flavor;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoaderKind {
    Fabric,
    Quilt,
    Forge,
    NeoForge,
    /// `mcmod.info` : vieux Forge, aucune règle de dépendance.
    Legacy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DepKind {
    Required,
    /// Fabric / Quilt `breaks`.
    Breaks,
    /// Forge / NeoForge `type = "incompatible"`.
    Incompatible,
    /// Fabric `conflicts`, NeoForge `discouraged` (avertissement).
    Conflicts,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dep {
    pub id: String,
    /// Plage brute (`*` ou vide : toutes versions). Un tableau Fabric est joint par ` || `.
    pub range: String,
    pub kind: DepKind,
    /// `BOTH`, `CLIENT` ou `SERVER` (vide : `BOTH`).
    pub side: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModMeta {
    pub id: String,
    pub name: Option<String>,
    /// `None` : version inconnue (modèle non résolu, absente).
    pub version: Option<String>,
    pub kind: LoaderKind,
    /// Autres ids fournis (`provides`), avec leur version propre le cas échéant.
    pub provides: Vec<(String, Option<String>)>,
    pub deps: Vec<Dep>,
}

impl ModMeta {
    pub fn flavor(&self) -> Flavor {
        match self.kind {
            LoaderKind::Fabric | LoaderKind::Quilt => Flavor::Fabric,
            _ => Flavor::Maven,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct JarMeta {
    /// Mods déclarés à la racine du jar (tous formats confondus).
    pub mods: Vec<ModMeta>,
    /// Ids fournis par les jars imbriqués (id, version).
    pub nested: Vec<(String, Option<String>)>,
    pub has_fabric: bool,
    pub has_quilt: bool,
    /// `META-INF/mods.toml`.
    pub has_forge: bool,
    /// `META-INF/neoforge.mods.toml`.
    pub has_neoforge: bool,
    pub has_legacy: bool,
}

impl JarMeta {
    pub fn is_empty(&self) -> bool {
        !(self.has_fabric || self.has_quilt || self.has_forge || self.has_neoforge || self.has_legacy)
    }
}
