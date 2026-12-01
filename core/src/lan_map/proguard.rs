//! Lecture des mappings Proguard (noms officiels).

use std::collections::HashMap;

/// (clé, classe Mojang) des classes dont l'agent a besoin.
pub(super) const CLASSES: &[(&str, &str)] =
    &[("minecraft", "net.minecraft.client.Minecraft"), ("integrated", "net.minecraft.client.server.IntegratedServer")];

/// (clé, classe Mojang déclarante, membre Mojang, nombre de paramètres ; -1 = champ).
pub(super) const MEMBERS: &[(&str, &str, &str, i32)] = &[
    ("mc.getInstance", "net.minecraft.client.Minecraft", "getInstance", 0),
    ("mc.getSingleplayerServer", "net.minecraft.client.Minecraft", "getSingleplayerServer", 0),
    ("mc.player", "net.minecraft.client.Minecraft", "player", -1),
    ("is.publishServer", "net.minecraft.client.server.IntegratedServer", "publishServer", 3),
    ("is.isPublished", "net.minecraft.client.server.IntegratedServer", "isPublished", 0),
    ("server.getDefaultGameType", "net.minecraft.server.MinecraftServer", "getDefaultGameType", 0),
    ("loop.execute", "net.minecraft.util.thread.BlockableEventLoop", "execute", 1),
];

pub(super) struct PgMember {
    pub(super) ret: String,
    pub(super) name: String,
    pub(super) params: Vec<String>,
    pub(super) obf: String,
    pub(super) method: bool,
}

pub(super) struct PgClass {
    pub(super) obf: String,
    pub(super) members: Vec<PgMember>,
}

pub(super) struct Proguard {
    /// Nom Mojang -> nom obfusqué, pour toutes les classes.
    pub(super) obf_of: HashMap<String, String>,
    /// Membres, pour les seules classes utiles.
    pub(super) classes: HashMap<String, PgClass>,
}

pub(super) fn parse_member(line: &str) -> Option<PgMember> {
    let (left, obf) = line.trim().split_once(" -> ")?;
    let mut left = left;
    // Préfixe `12:15:` des numéros de ligne.
    for _ in 0..2 {
        match left.split_once(':') {
            Some((n, rest)) if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => left = rest,
            _ => break,
        }
    }
    let (ret, rest) = left.split_once(' ')?;
    if let Some(open) = rest.find('(') {
        let close = rest.find(')')?;
        let params = rest[open + 1..close].split(',').filter(|p| !p.is_empty()).map(str::to_string).collect();
        Some(PgMember {
            ret: ret.to_string(),
            name: rest[..open].to_string(),
            params,
            obf: obf.to_string(),
            method: true,
        })
    } else {
        Some(PgMember {
            ret: ret.to_string(),
            name: rest.to_string(),
            params: vec![],
            obf: obf.to_string(),
            method: false,
        })
    }
}

pub(super) fn parse_proguard(text: &str) -> Proguard {
    let wanted: Vec<&str> = MEMBERS.iter().map(|m| m.1).collect();
    let mut p = Proguard { obf_of: HashMap::new(), classes: HashMap::new() };
    let mut current: Option<String> = None;
    for line in text.lines() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if !line.starts_with(' ') {
            current = None;
            if let Some((moj, obf)) = line.trim_end_matches(':').split_once(" -> ") {
                p.obf_of.insert(moj.to_string(), obf.to_string());
                if wanted.contains(&moj) {
                    p.classes.insert(moj.to_string(), PgClass { obf: obf.to_string(), members: vec![] });
                    current = Some(moj.to_string());
                }
            }
        } else if let Some(c) = current.as_ref().and_then(|c| p.classes.get_mut(c)) {
            if let Some(m) = parse_member(line) {
                c.members.push(m);
            }
        }
    }
    p
}
