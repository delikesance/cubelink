//! Validation des entrées et conversion entre lignes SQLite et types du cœur.

use core_lib::types::{Error, Friend, FriendRequest, Result, TrustLevel, VerifyCode};
use rusqlite::Row;

use super::MAX_NAME_CHARS;

pub(super) fn db(e: rusqlite::Error) -> Error {
    Error::Other(format!("base des amis : {e}"))
}

pub(super) fn now() -> i64 {
    crate::util::now_secs() as i64
}

pub(super) fn check_key(key: &str) -> Result<()> {
    let ok = key.len() == 64 && key.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    if ok {
        Ok(())
    } else {
        Err(Error::Invalid(format!("clé publique invalide (64 caractères hexadécimaux minuscules attendus) : {key:?}")))
    }
}

pub(super) fn check_name(name: &str) -> Result<()> {
    if name.trim().is_empty() {
        return Err(Error::Invalid("nom vide".into()));
    }
    if name.chars().count() > MAX_NAME_CHARS {
        return Err(Error::Invalid(format!("nom trop long (max {MAX_NAME_CHARS} caractères)")));
    }
    if name.chars().any(char::is_control) {
        return Err(Error::Invalid("nom : caractères de contrôle interdits".into()));
    }
    Ok(())
}

/// Format `XXXX · XXXX · XXXX · XXXX` (hex majuscules).
pub(super) fn check_verify_code(code: &str) -> Result<()> {
    let groups: Vec<&str> = code.split(" · ").collect();
    let ok = groups.len() == 4
        && groups.iter().all(|g| g.len() == 4 && g.bytes().all(|b| matches!(b, b'0'..=b'9' | b'A'..=b'F')));
    if ok {
        Ok(())
    } else {
        Err(Error::Invalid(format!(
            "code de vérification invalide (format « XXXX · XXXX · XXXX · XXXX » attendu) : {code:?}"
        )))
    }
}

pub(super) fn trust_str(t: &TrustLevel) -> &'static str {
    match t {
        TrustLevel::Ask => "ask",
        TrustLevel::Always => "always",
    }
}

pub(super) fn parse_trust(s: &str) -> rusqlite::Result<TrustLevel> {
    match s {
        "ask" => Ok(TrustLevel::Ask),
        "always" => Ok(TrustLevel::Always),
        other => Err(rusqlite::Error::FromSqlConversionFailure(
            2,
            rusqlite::types::Type::Text,
            format!("niveau de confiance inconnu : {other}").into(),
        )),
    }
}

pub(super) fn row_to_friend(r: &Row<'_>) -> rusqlite::Result<Friend> {
    let trust: String = r.get(2)?;
    Ok(Friend { public_key: r.get(0)?, name: r.get(1)?, trust: parse_trust(&trust)?, added_at: r.get(3)? })
}

pub(super) fn row_to_request(r: &Row<'_>) -> rusqlite::Result<FriendRequest> {
    Ok(FriendRequest {
        public_key: r.get(0)?,
        name: r.get(1)?,
        verify_code: VerifyCode(r.get(2)?),
        received_at: r.get(3)?,
    })
}

/// Échappe `%`, `_` et `\` pour un `LIKE ... ESCAPE '\'`.
pub(super) fn like_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    for c in s.chars() {
        if matches!(c, '%' | '_' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}
