//! Forme canonique du manifeste et empreintes.

use crate::types::{Manifest, Sha256Hex};
use serde_json::Value;
use sha2::{Digest, Sha256};

pub(super) fn write_canonical(v: &Value, out: &mut String) {
    match v {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            out.push('{');
            for (i, k) in keys.into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&Value::String(k.clone()).to_string());
                out.push(':');
                write_canonical(&map[k], out);
            }
            out.push('}');
        }
        Value::Array(a) => {
            out.push('[');
            for (i, x) in a.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_canonical(x, out);
            }
            out.push(']');
        }
        other => out.push_str(&other.to_string()),
    }
}

/// Sérialisation canonique : JSON à clés triées, sans espaces.
pub fn canonical_json(m: &Manifest) -> String {
    let v = serde_json::to_value(m).expect("Manifest est sérialisable");
    let mut s = String::new();
    write_canonical(&v, &mut s);
    s
}

/// SHA-256 (hex minuscule) de la sérialisation canonique.
///
/// NB (S1M) : le champ `sha1` (jars de `mods/`) fait partie de la sérialisation canonique quand il
/// est présent ; le hash d'un manifeste généré par cette version diffère donc de celui des versions
/// antérieures. Un manifeste sans sha1 garde exactement l'ancienne sérialisation (donc l'ancien hash).
/// Idem pour `cf_fingerprint`. Ce hash ne sert qu'à nommer le transfert côté invité (jamais comparé entre pairs).
pub fn manifest_hash(m: &Manifest) -> Sha256Hex {
    hex::encode(Sha256::digest(canonical_json(m).as_bytes()))
}

/// Empreinte du modpack d'un serveur de groupe (`PackPin::manifest_hash`) : seulement les fichiers de `mods/` (ce que
/// `build_manifest` prend avec les options par défaut), sans le nom. Un manifeste servi avec les configs donne la même
/// empreinte que celui de l'instance qu'il décrit.
pub fn pack_pin_hash(m: &Manifest) -> Sha256Hex {
    let mut pin = m.clone();
    pin.name = String::new();
    pin.files.retain(|f| f.path.starts_with("mods/"));
    manifest_hash(&pin)
}

// ---------- Validation (côté invité) ----------
