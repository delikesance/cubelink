//! Format des messages du protocole : encodage signé, décodage, engagements et lecture/écriture de trames.

use std::time::Duration;

use core_lib::types::{Error, Result};
use ed25519_dalek::Signature;
use iroh::endpoint::{Connection, ConnectionError, RecvStream, SendStream};
use rand::Rng;
use sha2::{Digest, Sha256};

use super::{
    check_name, net, COMMIT_DOMAIN, HEADER_LEN, K_COMMIT, K_DECISION, K_REQUEST, K_REQUEST_V2, K_REVEAL, MAX_FRAME,
    MAX_SKEW_SECS, SESSION_DOMAIN, SIGN_DOMAIN, SIG_LEN,
};
use crate::friend_code;
use crate::identity::Identity;
use crate::util::now_secs;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Body {
    Request {
        name: String,
        commit: [u8; 32],
        token: friend_code::Token,
    },
    /// REQUEST sans jeton (ancienne version de l'application).
    LegacyRequest {
        name: String,
        commit: [u8; 32],
    },
    Commit {
        commit_a: [u8; 32],
        commit_b: [u8; 32],
    },
    Reveal {
        session: [u8; 32],
        nonce: [u8; 32],
    },
    Decision {
        session: [u8; 32],
        accept: bool,
        name: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Msg {
    pub(super) from: [u8; 32],
    pub(super) to: [u8; 32],
    pub(super) ts: u64,
    pub(super) body: Body,
}

pub(super) fn signed_bytes(body: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(SIGN_DOMAIN.len() + body.len());
    v.extend_from_slice(SIGN_DOMAIN);
    v.extend_from_slice(body);
    v
}

pub(super) fn put_str(b: &mut Vec<u8>, s: &str) {
    b.extend_from_slice(&(s.len() as u16).to_be_bytes());
    b.extend_from_slice(s.as_bytes());
}

pub(super) fn encode(msg: &Msg, id: &Identity) -> Vec<u8> {
    let mut b = Vec::with_capacity(256);
    b.push(match msg.body {
        Body::Request { .. } => K_REQUEST_V2,
        Body::LegacyRequest { .. } => K_REQUEST,
        Body::Commit { .. } => K_COMMIT,
        Body::Reveal { .. } => K_REVEAL,
        Body::Decision { .. } => K_DECISION,
    });
    b.extend_from_slice(&msg.from);
    b.extend_from_slice(&msg.to);
    b.extend_from_slice(&msg.ts.to_be_bytes());
    match &msg.body {
        Body::Request { name, commit, token } => {
            put_str(&mut b, name);
            b.extend_from_slice(commit);
            b.extend_from_slice(token);
        }
        Body::LegacyRequest { name, commit } => {
            put_str(&mut b, name);
            b.extend_from_slice(commit);
        }
        Body::Commit { commit_a, commit_b } => {
            b.extend_from_slice(commit_a);
            b.extend_from_slice(commit_b);
        }
        Body::Reveal { session, nonce } => {
            b.extend_from_slice(session);
            b.extend_from_slice(nonce);
        }
        Body::Decision { session, accept, name } => {
            b.extend_from_slice(session);
            b.push(u8::from(*accept));
            put_str(&mut b, name);
        }
    }
    let sig = id.sign(&signed_bytes(&b));
    b.extend_from_slice(&sig.to_bytes());
    b
}

struct Rd<'a>(&'a [u8]);

impl Rd<'_> {
    fn take(&mut self, n: usize) -> Result<&[u8]> {
        if self.0.len() < n {
            return Err(Error::Invalid("message tronqué".into()));
        }
        let (a, b) = self.0.split_at(n);
        self.0 = b;
        Ok(a)
    }
    fn arr(&mut self) -> Result<[u8; 32]> {
        Ok(self.take(32)?.try_into().expect("32 octets"))
    }
    fn string(&mut self) -> Result<String> {
        let n = usize::from(u16::from_be_bytes(self.take(2)?.try_into().expect("2 octets")));
        let s = String::from_utf8(self.take(n)?.to_vec()).map_err(|_| Error::Invalid("UTF-8 invalide".into()))?;
        check_name(&s)?;
        Ok(s)
    }
}

/// Analyse puis vérifie la signature ; aucun message non signé correctement n'est exposé.
pub(super) fn decode(frame: &[u8]) -> Result<Msg> {
    if frame.len() < HEADER_LEN + SIG_LEN || frame.len() > MAX_FRAME {
        return Err(Error::Invalid("taille de message invalide".into()));
    }
    let (body, sig) = frame.split_at(frame.len() - SIG_LEN);
    let mut r = Rd(body);
    let kind = r.take(1)?[0];
    let from = r.arr()?;
    let to = r.arr()?;
    let ts = u64::from_be_bytes(r.take(8)?.try_into().expect("8 octets"));
    let parsed = match kind {
        K_REQUEST => Body::LegacyRequest { name: r.string()?, commit: r.arr()? },
        K_REQUEST_V2 => Body::Request {
            name: r.string()?,
            commit: r.arr()?,
            token: r.take(friend_code::TOKEN_LEN)?.try_into().expect("16 octets"),
        },
        K_COMMIT => Body::Commit { commit_a: r.arr()?, commit_b: r.arr()? },
        K_REVEAL => Body::Reveal { session: r.arr()?, nonce: r.arr()? },
        K_DECISION => {
            let session = r.arr()?;
            let accept = match r.take(1)?[0] {
                0 => false,
                1 => true,
                _ => return Err(Error::Invalid("décision invalide".into())),
            };
            Body::Decision { session, accept, name: r.string()? }
        }
        _ => return Err(Error::Invalid("type de message inconnu".into())),
    };
    if !r.0.is_empty() {
        return Err(Error::Invalid("octets en trop".into()));
    }
    let sig = Signature::from_bytes(sig.try_into().expect("64 octets"));
    if !Identity::verify(&hex::encode(from), &signed_bytes(body), &sig) {
        return Err(Error::Auth("signature invalide".into()));
    }
    Ok(Msg { from, to, ts, body: parsed })
}

pub(super) fn commitment(pk: &[u8; 32], nonce: &[u8; 32]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(COMMIT_DOMAIN);
    h.update(pk);
    h.update(nonce);
    h.finalize().into()
}

pub(super) fn session_id(commit_a: &[u8; 32], commit_b: &[u8; 32]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(SESSION_DOMAIN);
    h.update(commit_a);
    h.update(commit_b);
    h.finalize().into()
}

pub(super) fn random32() -> [u8; 32] {
    let mut n = [0u8; 32];
    rand::rand_core::UnwrapErr(rand::rngs::SysRng).fill_bytes(&mut n);
    n
}

/// Destinataire, expéditeur attendu et horodatage borné (anti-rejeu).
pub(super) fn check_header(m: &Msg, expected_from: Option<&[u8; 32]>, me: &[u8; 32]) -> Result<()> {
    if &m.to != me {
        return Err(Error::Auth("message destiné à un autre pair".into()));
    }
    if expected_from.is_some_and(|f| f != &m.from) {
        return Err(Error::Auth("expéditeur inattendu".into()));
    }
    if m.ts.abs_diff(now_secs()) > MAX_SKEW_SECS {
        return Err(Error::Auth("horodatage hors fenêtre".into()));
    }
    Ok(())
}

/// L'hôte a-t-il fermé avec ce code applicatif ([`TOKEN_REFUSED`], [`CROSSED`]) ? L'erreur du flux peut arriver avant
/// l'enregistrement de la raison de fermeture : on attend brièvement.
pub(super) async fn closed_with(conn: &Connection, code: u32) -> bool {
    let is_refusal = |c: &Connection| matches!(c.close_reason(), Some(ConnectionError::ApplicationClosed(a)) if u64::from(a.error_code) == u64::from(code));
    if is_refusal(conn) {
        return true;
    }
    let _ = tokio::time::timeout(Duration::from_millis(500), conn.closed()).await;
    is_refusal(conn)
}

// ---------- framing ----------

pub(super) async fn write_frame(send: &mut SendStream, data: &[u8]) -> Result<()> {
    if data.len() > MAX_FRAME {
        return Err(Error::Invalid("message trop grand".into()));
    }
    send.write_all(&(data.len() as u32).to_be_bytes()).await.map_err(net)?;
    send.write_all(data).await.map_err(net)
}

pub(super) async fn read_frame(recv: &mut RecvStream, timeout: Duration) -> Result<Vec<u8>> {
    let fut = async {
        let mut len = [0u8; 4];
        recv.read_exact(&mut len).await.map_err(net)?;
        let len = u32::from_be_bytes(len) as usize;
        if len == 0 || len > MAX_FRAME {
            return Err(Error::Invalid("taille de message hors bornes".into()));
        }
        let mut buf = vec![0u8; len];
        recv.read_exact(&mut buf).await.map_err(net)?;
        Ok(buf)
    };
    tokio::time::timeout(timeout, fut).await.map_err(|_| Error::Network("délai dépassé".into()))?
}

// ---------- état partagé ----------
