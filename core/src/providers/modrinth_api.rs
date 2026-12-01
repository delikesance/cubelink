//! Tâche P1m : client de l'API Modrinth v2 (recherche, versions, reconnaissance par hash).

use std::collections::HashMap;

use reqwest::{RequestBuilder, Response};
use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::json;

use crate::types::{Error, Loader, Result};

pub const DEFAULT_BASE_URL: &str = "https://api.modrinth.com/v2";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SearchFilters {
    pub minecraft_version: Option<String>,
    /// Loaders de la facette `categories` (noms Modrinth, vide : aucun filtre). Plusieurs noms
    /// forment un groupe OU (ex. Quilt exécute aussi les mods Fabric).
    pub loaders: Vec<String>,
    /// Ex. "mod", "modpack", "resourcepack", "shader".
    pub project_type: Option<String>,
    pub limit: Option<u32>,
    pub offset: Option<u32>,
    /// Tri Modrinth (`index`) : « relevance », « downloads », « updated », « newest », « follows ».
    pub sort: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct SearchHit {
    pub project_id: String,
    pub slug: String,
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub downloads: u64,
    #[serde(default)]
    pub icon_url: Option<String>,
    #[serde(default)]
    pub author: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct SearchResult {
    pub hits: Vec<SearchHit>,
    #[serde(default)]
    pub total_hits: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct FileHashes {
    #[serde(default)]
    pub sha1: String,
    #[serde(default)]
    pub sha512: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct VersionFile {
    pub url: String,
    pub filename: String,
    #[serde(default)]
    pub primary: bool,
    #[serde(default)]
    pub size: u64,
    pub hashes: FileHashes,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Dependency {
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub version_id: Option<String>,
    /// "required", "optional", "incompatible" ou "embedded".
    pub dependency_type: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Version {
    pub id: String,
    pub project_id: String,
    #[serde(default)]
    pub name: String,
    pub version_number: String,
    /// Date de publication ISO 8601.
    #[serde(default)]
    pub date_published: String,
    /// `release`, `beta` ou `alpha` (vide si l'API ne le dit pas).
    #[serde(default)]
    pub version_type: String,
    #[serde(default)]
    pub game_versions: Vec<String>,
    #[serde(default)]
    pub loaders: Vec<String>,
    #[serde(default)]
    pub files: Vec<VersionFile>,
    #[serde(default)]
    pub dependencies: Vec<Dependency>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct GalleryImage {
    /// Version réduite (environ 350 px de large) : seulement en secours de `raw_url` (trop petite pour la visionneuse).
    pub url: String,
    /// Image d'origine, en pleine résolution.
    #[serde(default)]
    pub raw_url: Option<String>,
    #[serde(default)]
    pub featured: bool,
    #[serde(default)]
    pub ordering: Option<i64>,
}

/// Fiche d'un projet (`GET /project/{id}`), champs utiles à l'illustration.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Project {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub slug: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub description: String,
    /// Description longue (Markdown, avec parfois du HTML).
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub icon_url: Option<String>,
    /// Couleur 0xRRGGBB ou absente.
    #[serde(default)]
    pub color: Option<u64>,
    #[serde(default)]
    pub gallery: Vec<GalleryImage>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct MemberUser {
    #[serde(default)]
    pub username: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ProjectMember {
    #[serde(default)]
    pub role: String,
    pub user: MemberUser,
}

pub struct ModrinthClient {
    http: reqwest::Client,
    base_url: String,
    user_agent: String,
}

impl ModrinthClient {
    /// `user_agent` : ex. « cubelink/0.1 (contact) », fourni par l'appelant (exigé par Modrinth).
    pub fn new(user_agent: impl Into<String>) -> Self {
        Self::with_base_url(DEFAULT_BASE_URL, user_agent)
    }

    pub fn with_base_url(base_url: impl Into<String>, user_agent: impl Into<String>) -> Self {
        let user_agent: String = user_agent.into();
        Self {
            http: super::http::api_client(&user_agent, true),
            base_url: base_url.into().trim_end_matches('/').to_string(),
            user_agent,
        }
    }

    /// Délais personnalisés (tests : un serveur muet doit échouer vite).
    #[cfg(test)]
    fn with_timeouts(base_url: impl Into<String>, user_agent: impl Into<String>, t: super::http::Timeouts) -> Self {
        let user_agent: String = user_agent.into();
        Self {
            http: super::http::client_with(t, Some(&user_agent), true),
            base_url: base_url.into().trim_end_matches('/').to_string(),
            user_agent,
        }
    }

    fn url(&self, path: &str) -> String {
        format!("{}{}", self.base_url, path)
    }

    fn get(&self, path: &str) -> RequestBuilder {
        self.http.get(self.url(path)).header("User-Agent", &self.user_agent)
    }

    async fn send(&self, req: RequestBuilder, what: &str) -> Result<Response> {
        let resp = req.send().await.map_err(|e| Error::Network(e.to_string()))?;
        let status = resp.status();
        match status.as_u16() {
            200..=299 => Ok(resp),
            404 => Err(Error::NotFound(what.to_string())),
            429 => {
                let wait = resp
                    .headers()
                    .get("Retry-After")
                    .and_then(|v| v.to_str().ok())
                    .map(|s| format!("réessayer dans {s} s"))
                    .unwrap_or_else(|| "délai d'attente inconnu".to_string());
                Err(Error::Network(format!("Modrinth limite le débit (HTTP 429) : {wait}")))
            }
            code => Err(Error::Network(format!("HTTP {code} pour {what}"))),
        }
    }

    async fn json<T: DeserializeOwned>(&self, req: RequestBuilder, what: &str) -> Result<T> {
        let resp = self.send(req, what).await?;
        let bytes = resp.bytes().await.map_err(|e| Error::Network(e.to_string()))?;
        serde_json::from_slice(&bytes).map_err(|e| Error::Network(format!("réponse Modrinth invalide ({what}) : {e}")))
    }

    pub async fn search(&self, query: &str, filters: &SearchFilters) -> Result<SearchResult> {
        let mut params: Vec<(&str, String)> = vec![("query", query.to_string())];
        if let Some(f) = facets(filters) {
            params.push(("facets", f));
        }
        if let Some(l) = filters.limit {
            params.push(("limit", l.to_string()));
        }
        if let Some(o) = filters.offset {
            params.push(("offset", o.to_string()));
        }
        if let Some(s) = &filters.sort {
            params.push(("index", s.clone()));
        }
        self.json(self.get("/search").query(&params), "recherche Modrinth").await
    }

    pub async fn project_versions(
        &self,
        project_id: &str,
        minecraft_version: Option<&str>,
        loader: Option<Loader>,
    ) -> Result<Vec<Version>> {
        let mut params: Vec<(&str, String)> = Vec::new();
        if let Some(v) = minecraft_version {
            params.push(("game_versions", json!([v]).to_string()));
        }
        if let Some(l) = loader.and_then(loader_name) {
            params.push(("loaders", json!([l]).to_string()));
        }
        let path = format!("/project/{}/version", encode_segment(project_id));
        self.json(self.get(&path).query(&params), &format!("projet Modrinth {project_id}")).await
    }

    /// Fiche d'un projet.
    pub async fn project(&self, project_id: &str) -> Result<Project> {
        let path = format!("/project/{}", encode_segment(project_id));
        self.json(self.get(&path), &format!("projet Modrinth {project_id}")).await
    }

    /// Membres de l'équipe d'un projet (`GET /project/{id}/members`).
    pub async fn project_members(&self, project_id: &str) -> Result<Vec<ProjectMember>> {
        let path = format!("/project/{}/members", encode_segment(project_id));
        self.json(self.get(&path), &format!("équipe du projet Modrinth {project_id}")).await
    }

    /// Une version par identifiant.
    pub async fn version(&self, version_id: &str) -> Result<Version> {
        let path = format!("/version/{}", encode_segment(version_id));
        self.json(self.get(&path), &format!("version Modrinth {version_id}")).await
    }

    /// Version correspondant à un sha1 de fichier ; `Ok(None)` si Modrinth ne le connaît pas.
    pub async fn version_from_hash(&self, sha1: &str) -> Result<Option<Version>> {
        let path = format!("/version_file/{}", encode_segment(sha1));
        let req = self.get(&path).query(&[("algorithm", "sha1")]);
        match self.json(req, &format!("hash {sha1}")).await {
            Ok(v) => Ok(Some(v)),
            Err(Error::NotFound(_)) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Reconnaissance par lot : map hash (sha1) -> version. Les hashes inconnus sont absents.
    pub async fn versions_from_hashes(&self, hashes: &[String]) -> Result<HashMap<String, Version>> {
        if hashes.is_empty() {
            return Ok(HashMap::new());
        }
        let req = self
            .http
            .post(self.url("/version_files"))
            .header("User-Agent", &self.user_agent)
            .json(&json!({"hashes": hashes, "algorithm": "sha1"}));
        self.json(req, "lot de hashes Modrinth").await
    }
}

fn loader_name(l: Loader) -> Option<&'static str> {
    match l {
        Loader::Vanilla => None,
        Loader::NeoForge => Some("neoforge"),
        Loader::Fabric => Some("fabric"),
        Loader::Quilt => Some("quilt"),
        Loader::Forge => Some("forge"),
    }
}

/// Segment de chemin : protège `/`, `?`, `#` et `%`.
fn encode_segment(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// `[["versions:1.21.1"],["categories:neoforge"],["project_type:mod"]]` (ET entre groupes, OU dans un groupe).
fn facets(f: &SearchFilters) -> Option<String> {
    let mut groups: Vec<Vec<String>> = Vec::new();
    if let Some(v) = &f.minecraft_version {
        groups.push(vec![format!("versions:{v}")]);
    }
    if !f.loaders.is_empty() {
        groups.push(f.loaders.iter().map(|l| format!("categories:{l}")).collect());
    }
    if let Some(t) = &f.project_type {
        groups.push(vec![format!("project_type:{t}")]);
    }
    if groups.is_empty() {
        None
    } else {
        Some(serde_json::to_string(&groups).expect("facets sérialisables"))
    }
}

#[cfg(test)]
mod tests;
