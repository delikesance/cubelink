//! Outils de test : état complet sur un dossier temporaire.

use super::*;
use crate::p2p_backend::UnavailableBackend;

pub type Events = Arc<Mutex<Vec<(String, serde_json::Value)>>>;

pub fn test_state(dir: &Path) -> (Arc<AppState>, Events) {
    let events: Events = Arc::new(Mutex::new(Vec::new()));
    let ev = events.clone();
    let sink: EventSink = Arc::new(move |n, v| lock(&ev).push((n.to_string(), v)));
    (Arc::new(AppState::new(dir, sink, Arc::new(UnavailableBackend)).unwrap()), events)
}
