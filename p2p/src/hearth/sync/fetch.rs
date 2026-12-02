//! Rapatriement d'une collection depuis des pairs.

use std::time::Duration;

use futures_util::StreamExt;
use iroh::{Endpoint, EndpointAddr};
use iroh_blobs::api::blobs::BlobStatus;
use iroh_blobs::format::collection::Collection;
use iroh_blobs::hashseq::HashSeq;
use iroh_blobs::protocol::{ChunkRanges, GetRequest};
use iroh_blobs::{Hash, HashAndFormat};

use super::{
    check_incoming, check_names, store_err, tag_name, FetchOptions, FetchReport, SyncError, WorldStore,
    CONNECT_TIMEOUT, MAX_META_BYTES, MAX_WORLD_FILES, PROGRESS_SLACK,
};
use crate::hearth::model::GroupId;
use crate::hearth::proto::HEARTH_BLOBS_ALPN;
use crate::hearth::version::BlobHash;

impl WorldStore {
    /// Rapatrie la collection `collection` du groupe `group` depuis `peers` (essayés dans l'ordre ; le travail
    /// déjà reçu est conservé d'un pair à l'autre). `expected_total` est la taille signée dans l'en-tête de la
    /// version : le monde reçu doit la faire exactement, et rien de plus n'est accepté du réseau.
    pub async fn fetch(
        &self,
        endpoint: &Endpoint,
        group: &GroupId,
        peers: &[EndpointAddr],
        collection: &BlobHash,
        expected_total: u64,
        opts: &FetchOptions,
    ) -> Result<FetchReport, SyncError> {
        check_incoming(expected_total, opts)?;
        let root = Hash::from_bytes(*collection);
        // Protège ce qui arrive du ramasse-miettes pendant le travail.
        let _pin = self.store().tags().temp_tag(HashAndFormat::hash_seq(root)).await.map_err(store_err)?;
        let mut last_err = SyncError::NoPeer;
        let mut downloaded_total = 0u64;
        for addr in peers {
            let before = downloaded_total;
            match self.fetch_from(endpoint, addr, root, expected_total, opts, &mut downloaded_total).await {
                Ok(mut report) => {
                    report.downloaded_bytes = downloaded_total;
                    self.store()
                        .tags()
                        .set(tag_name(group, &root), HashAndFormat::hash_seq(root))
                        .await
                        .map_err(store_err)?;
                    self.inner.index.register(*group, root);
                    return Ok(report);
                }
                // Un monde qui ment (noms, taille) est refusé net : inutile d'essayer un autre pair avec le même
                // en-tête signé.
                Err(
                    e @ (SyncError::Invalid(_)
                    | SyncError::SizeMismatch { .. }
                    | SyncError::TooLarge(_)
                    | SyncError::Oversize { .. }
                    | SyncError::NoSpace { .. }),
                ) => return Err(e),
                Err(e) => {
                    tracing::debug!(pair = %addr.id, recu = downloaded_total - before, "rapatriement échoué : {e}");
                    last_err = e;
                }
            }
        }
        Err(last_err)
    }

    async fn fetch_from(
        &self,
        endpoint: &Endpoint,
        addr: &EndpointAddr,
        root: Hash,
        expected_total: u64,
        opts: &FetchOptions,
        downloaded: &mut u64,
    ) -> Result<FetchReport, SyncError> {
        let conn = tokio::time::timeout(CONNECT_TIMEOUT, endpoint.connect(addr.clone(), HEARTH_BLOBS_ALPN))
            .await
            .map_err(|_| SyncError::Net("pair injoignable".into()))?
            .map_err(|e| SyncError::Net(format!("pair injoignable : {e}")))?;
        let result = self.fetch_on(&conn, root, expected_total, opts, downloaded).await;
        conn.close(0u32.into(), b"");
        result
    }

    /// Exécute une requête en ne demandant que ce qui manque ; coupe dès que `limit` octets sont dépassés.
    async fn run_request(
        &self,
        conn: &iroh::endpoint::Connection,
        request: GetRequest,
        limit: u64,
        base: u64,
        opts: &FetchOptions,
        downloaded: &mut u64,
    ) -> Result<(), SyncError> {
        let local = self.store().remote().local_for_request(request).await.map_err(store_err)?;
        if local.is_complete() {
            return Ok(());
        }
        let mut stream = self.store().remote().execute_get(conn.clone(), local.missing()).stream();
        let mut last = 0u64;
        let mut reported_at = std::time::Instant::now();
        while let Some(item) = stream.next().await {
            match item {
                iroh_blobs::api::remote::GetProgressItem::Progress(n) => {
                    if n > limit {
                        return Err(SyncError::Invalid(format!(
                            "le pair envoie plus que prévu ({n} > {limit} octets)"
                        )));
                    }
                    *downloaded += n.saturating_sub(last);
                    last = n;
                    if let Some(cb) = &opts.on_progress {
                        if reported_at.elapsed() >= Duration::from_millis(200) {
                            reported_at = std::time::Instant::now();
                            cb(base + last);
                        }
                    }
                }
                iroh_blobs::api::remote::GetProgressItem::Done(_) => {
                    if let Some(cb) = &opts.on_progress {
                        cb(base + last);
                    }
                    return Ok(());
                }
                iroh_blobs::api::remote::GetProgressItem::Error(e) => return Err(SyncError::Net(format!("{e}"))),
            }
        }
        Err(SyncError::Net("transfert interrompu".into()))
    }

    async fn fetch_on(
        &self,
        conn: &iroh::endpoint::Connection,
        root: Hash,
        expected_total: u64,
        opts: &FetchOptions,
        downloaded: &mut u64,
    ) -> Result<FetchReport, SyncError> {
        let start = *downloaded;
        let limit_list = (MAX_WORLD_FILES as u64 + 1) * 32 + PROGRESS_SLACK;
        // 1) la liste des hachages (blob racine seul).
        self.run_request(conn, GetRequest::blob(root), limit_list, 0, opts, downloaded).await?;
        let list = self.store().blobs().get_bytes(root).await.map_err(store_err)?;
        let seq = HashSeq::new(list).ok_or_else(|| SyncError::Invalid("liste de hachages mal formée".into()))?;
        if seq.is_empty() || seq.len() > MAX_WORLD_FILES + 1 {
            return Err(SyncError::Invalid(format!("nombre de fichiers invalide ({})", seq.len().saturating_sub(1))));
        }
        // 2) les noms (premier enfant), puis validation avant de rapatrier le moindre fichier.
        let meta_req = GetRequest::builder().root(ChunkRanges::all()).child(0, ChunkRanges::all()).build(root);
        self.run_request(conn, meta_req, limit_list + MAX_META_BYTES, 0, opts, downloaded).await?;
        let coll = Collection::load(root, self.store())
            .await
            .map_err(|e| SyncError::Invalid(format!("collection illisible : {e}")))?;
        let files = check_names(coll.iter().map(|(n, _)| n.as_str()))?;
        // Ce qu'il manquait avant le gros du transfert (mesuré sur les fichiers).
        let mut missing_files = 0usize;
        for (_, h) in coll.iter() {
            if !matches!(self.store().blobs().status(*h).await, Ok(BlobStatus::Complete { .. })) {
                missing_files += 1;
            }
        }
        // 3) les fichiers manquants, plafonnés par la taille signée de la version.
        let limit_files = expected_total.saturating_add(limit_list + MAX_META_BYTES + PROGRESS_SLACK);
        let base = *downloaded - start;
        self.run_request(conn, GetRequest::all(root), limit_files, base, opts, downloaded).await?;
        // Contrôle final : tout est là, et la taille est celle qui a été signée.
        let mut got = 0u64;
        for (name, h) in coll.iter() {
            match self.store().blobs().status(*h).await.map_err(store_err)? {
                BlobStatus::Complete { size } => got += size,
                _ => return Err(SyncError::Net(format!("fichier incomplet : {name}"))),
            }
        }
        if got != expected_total {
            return Err(SyncError::SizeMismatch { expected: expected_total, got });
        }
        Ok(FetchReport { files, missing_files, downloaded_bytes: *downloaded - start, total_size: got })
    }
}
