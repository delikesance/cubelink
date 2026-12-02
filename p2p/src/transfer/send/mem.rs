//! Transport en mémoire (tests et essais), sans réseau.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::{Arc, Mutex};

use core_lib::types::{Error, Result};

use super::{BlobTransport, FetchRequest, Host, PeerId};
use crate::util::lock;

/// « Réseau » en mémoire : annuaire des hôtes par identifiant.
#[derive(Default)]
pub struct MemNetwork {
    hosts: Mutex<HashMap<PeerId, Arc<Host>>>,
}

impl MemNetwork {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }
}

/// Un nœud du réseau en mémoire, identifié par `id` (sa « clé publique »).
pub struct MemTransport {
    net: Arc<MemNetwork>,
    id: PeerId,
    /// Coupure simulée : nombre d'octets servis dans un `fetch` avant `Error::Network`.
    cut_after: Mutex<Option<u64>>,
    /// Octets réellement transférés (hors préfixe déjà présent), tous `fetch` confondus.
    transferred: AtomicU64,
}

impl MemTransport {
    pub fn new(net: Arc<MemNetwork>, id: impl Into<PeerId>) -> Self {
        Self { net, id: id.into(), cut_after: Mutex::new(None), transferred: AtomicU64::new(0) }
    }

    /// Mode test : le prochain `fetch` échoue en `Error::Network` après `n` octets (une seule fois).
    pub fn with_cut_after(mut self, n: u64) -> Self {
        *self.cut_after.get_mut().unwrap_or_else(|p| p.into_inner()) = Some(n);
        self
    }

    /// Octets réellement transférés depuis la création.
    pub fn bytes_transferred(&self) -> u64 {
        self.transferred.load(std::sync::atomic::Ordering::Relaxed)
    }
}

const MEM_CHUNK: usize = 64 * 1024;

impl BlobTransport for MemTransport {
    async fn serve(&self, host: Arc<Host>) -> Result<()> {
        lock(&self.net.hosts).insert(self.id.clone(), host);
        Ok(())
    }

    async fn fetch(
        &self,
        peer: &str,
        req: &FetchRequest,
        on_bytes: &(dyn Fn(u64) + Send + Sync),
        cancel: &AtomicBool,
    ) -> Result<()> {
        use std::io::SeekFrom;
        use std::sync::atomic::Ordering;
        use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};

        let host = lock(&self.net.hosts)
            .get(peer)
            .cloned()
            .ok_or_else(|| Error::Network(format!("pair injoignable : {peer}")))?;
        // Autorisation indépendante de l'offset : mêmes contrôles que pour une requête à 0.
        let permit = host.authorize(&self.id, &req.sha256)?;
        let file_size = permit.file().size;
        if req.resume_from > file_size || req.resume_from > req.size {
            return Err(Error::Invalid(format!(
                "reprise hors bornes : offset {} > taille {}",
                req.resume_from,
                file_size.min(req.size)
            )));
        }
        // Reprise seulement si `dest` contient exactement `resume_from` octets, sinon on repart de 0.
        let mut offset = req.resume_from;
        if offset > 0 {
            let cur = tokio::fs::metadata(&req.dest).await.map(|m| m.len()).ok();
            if cur != Some(offset) {
                offset = 0;
            }
        }
        let mut src = tokio::fs::File::open(&permit.file().path).await?;
        let mut out = if offset > 0 {
            src.seek(SeekFrom::Start(offset)).await?;
            tokio::fs::OpenOptions::new().append(true).open(&req.dest).await?
        } else {
            tokio::fs::File::create(&req.dest).await?
        };
        let limit = lock(&self.cut_after).take();
        let mut buf = vec![0u8; MEM_CHUNK];
        let mut total = offset;
        let mut sent = 0u64;
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(Error::Cancelled);
            }
            let max = match limit {
                Some(l) => {
                    if sent >= l {
                        out.flush().await?;
                        return Err(Error::Network("coupure simulée".into()));
                    }
                    ((l - sent) as usize).min(buf.len())
                }
                None => buf.len(),
            };
            let n = src.read(&mut buf[..max]).await?;
            if n == 0 {
                break;
            }
            total += n as u64;
            if total > req.size {
                return Err(Error::Invalid("le pair envoie plus que la taille du manifeste".into()));
            }
            out.write_all(&buf[..n]).await?;
            sent += n as u64;
            self.transferred.fetch_add(n as u64, Ordering::Relaxed);
            on_bytes(n as u64);
        }
        out.flush().await?;
        Ok(())
    }
}

// ---------------------------------------------------------------------------------------------
// IrohTransport : iroh (QUIC) + iroh-blobs (BLAKE3 côté réseau)
// ---------------------------------------------------------------------------------------------
