//! Sortie du jeu : lecture des lignes, journal `latest.log` et masquage.

use super::*;
use super::plan::{Plan};

pub(super) async fn read_lines<R: AsyncRead + Unpin>(r: R, tx: mpsc::Sender<String>) {
    let mut reader = BufReader::new(r);
    let mut buf = Vec::new();
    loop {
        buf.clear();
        match reader.read_until(b'\n', &mut buf).await {
            Ok(0) | Err(_) => return,
            Ok(_) => {
                buf.truncate(MAX_LINE_BYTES);
                let line = String::from_utf8_lossy(&buf).trim_end_matches(['\r', '\n']).to_string();
                if tx.send(line).await.is_err() {
                    return;
                }
            }
        }
    }
}

/// Journal borné + filtre du jeton + limiteur de débit des événements.
pub(super) struct Sink {
    path: PathBuf,
    file: Option<tokio::fs::File>,
    written: u64,
    max: u64,
    secrets: Vec<String>,
    per_sec: u32,
    window: Instant,
    in_window: u32,
    pub(super) last_line: Option<String>,
    pub(super) tx: Option<mpsc::Sender<LaunchEvent>>,
}

impl Sink {
    pub(super) async fn open(path: PathBuf, plan: &Plan) -> Result<Self> {
        rotate(&path).await;
        let file = tokio::fs::File::create(&path).await?;
        let mut secrets: Vec<String> = plan.secrets.iter().filter(|s| s.len() >= 4).cloned().collect();
        secrets.sort_by_key(|s| std::cmp::Reverse(s.len()));
        Ok(Self {
            path,
            file: Some(file),
            written: 0,
            max: plan.opts.max_log_bytes.max(256),
            secrets,
            per_sec: plan.opts.output_lines_per_sec.max(1),
            window: Instant::now(),
            in_window: 0,
            last_line: None,
            tx: None,
        })
    }

    fn redact(&self, line: &str) -> String {
        let mut out = line.to_string();
        for s in &self.secrets {
            if out.contains(s.as_str()) {
                out = out.replace(s.as_str(), MASK);
            }
        }
        out
    }

    pub(super) async fn header(&mut self, program: &Path, args: &[String]) {
        self.write(&header_line(program, args)).await;
    }

    async fn write(&mut self, line: &str) {
        let len = line.len() as u64 + 1;
        if self.written + len > self.max {
            self.file = None; // ferme avant de renommer (Windows)
            rotate(&self.path).await;
            self.file = tokio::fs::File::create(&self.path).await.ok();
            self.written = 0;
        }
        if let Some(f) = self.file.as_mut() {
            let mut data = Vec::with_capacity(line.len() + 1);
            data.extend_from_slice(line.as_bytes());
            data.push(b'\n');
            if f.write_all(&data).await.is_ok() {
                let _ = f.flush().await;
                self.written += len;
            }
        }
    }

    pub(super) async fn push(&mut self, raw: &str) {
        let line = self.redact(raw);
        self.write(&line).await;
        if self.window.elapsed() >= Duration::from_secs(1) {
            self.window = Instant::now();
            self.in_window = 0;
        }
        if self.in_window < self.per_sec {
            self.in_window += 1;
            if let Some(tx) = &self.tx {
                // Les dernières places sont réservées aux événements d'état.
                if tx.capacity() > RESERVED_SLOTS {
                    let _ = tx.try_send(LaunchEvent::Output(line.clone()));
                }
            }
        }
        self.last_line = Some(line);
    }
}

/// `latest.log` -> `latest.log.old` (remplacé).
pub(super) async fn rotate(path: &Path) {
    if tokio::fs::metadata(path).await.is_ok() {
        let mut old = path.as_os_str().to_owned();
        old.push(".old");
        let old = PathBuf::from(old);
        let _ = tokio::fs::remove_file(&old).await;
        let _ = tokio::fs::rename(path, &old).await;
    }
}
