//! Packs de ressources et shaders d'une instance : liste, suppression, recherche au catalogue et installation.
//! Le dossier de l'instance fait foi ; l'origine (nom, icône, lien) est mémorisée dans `mods_meta.json`
//! sous la clé `resourcepacks/<fichier>` ou `shaderpacks/<fichier>`.

use crate::modding::adapter::{ProviderKind, UnifiedModSearchResult};
use crate::modmeta::ModMeta;
use serde_json::Value;
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind { Mod, Resource, Shader }

impl Kind {
    pub fn from_index(i: i32) -> Kind { match i { 1 => Kind::Resource, 2 => Kind::Shader, _ => Kind::Mod } }
    /// Dossier dans `.minecraft`.
    pub fn dir(self) -> &'static str { match self { Kind::Mod => "mods", Kind::Resource => "resourcepacks", Kind::Shader => "shaderpacks" } }
    pub fn modrinth_type(self) -> &'static str { match self { Kind::Mod => "mod", Kind::Resource => "resourcepack", Kind::Shader => "shader" } }
    pub fn curseforge_class(self) -> u32 { match self { Kind::Mod => 6, Kind::Resource => 12, Kind::Shader => 6552 } }
}

/// Clé du cache de métadonnées (les mods gardent le simple nom de fichier, compatible avec l'existant).
pub fn meta_key(kind: Kind, filename: &str) -> String {
    if kind == Kind::Mod { crate::modmeta::key(filename) } else { format!("{}/{}", kind.dir(), filename) }
}

pub fn content_dir(instance_id: &str, kind: Kind) -> PathBuf {
    crate::minecraft::adapter::MinecraftAdapter::get_instance_dir(instance_id).join(kind.dir())
}

/// Entrées du dossier : archives `.zip` et dossiers (les fichiers de réglages `.txt` des shaders sont ignorés), triées.
pub fn list(instance_id: &str, kind: Kind) -> Vec<String> {
    let Ok(rd) = std::fs::read_dir(content_dir(instance_id, kind)) else { return vec![] };
    let mut v: Vec<String> = rd.flatten().filter(|e| {
        let n = e.file_name().to_string_lossy().to_lowercase();
        e.path().is_dir() || n.ends_with(".zip")
    }).map(|e| e.file_name().to_string_lossy().to_string()).collect();
    v.sort_by_key(|n| n.to_lowercase());
    v
}

pub fn delete(instance_id: &str, kind: Kind, filename: &str) -> Result<(), String> {
    if filename.is_empty() || filename.contains('/') || filename.contains("..") { return Err("Nom de fichier invalide".into()); }
    let p = content_dir(instance_id, kind).join(filename);
    if p.is_dir() { std::fs::remove_dir_all(&p) } else { std::fs::remove_file(&p) }.map_err(|e| format!("Suppression impossible : {e}"))?;
    // les shaders gardent un fichier de réglages à côté de l'archive
    let _ = std::fs::remove_file(content_dir(instance_id, kind).join(format!("{filename}.txt")));
    let mut m = crate::modmeta::load(instance_id);
    if m.remove(&meta_key(kind, filename)).is_some() { crate::modmeta::save(instance_id, &m); }
    Ok(())
}

/// Recherche au catalogue (Modrinth et/ou CurseForge). Mods : filtrés par loader ; packs et shaders : par version de Minecraft seulement.
pub async fn search(client: &reqwest::Client, kind: Kind, query: &str, mc_version: &str, loader: Option<&str>, provider: &str) -> Vec<UnifiedModSearchResult> {
    if kind == Kind::Mod {
        return crate::minecraft::mods::search_mods(client, query, Some(mc_version), loader, Some(provider)).await.unwrap_or_default();
    }
    let mut out = Vec::new();
    if provider == "all" || provider == "modrinth" {
        let mut facets: Vec<Vec<String>> = vec![vec![format!("project_type:{}", kind.modrinth_type())]];
        if !mc_version.is_empty() { facets.push(vec![format!("versions:{mc_version}")]); }
        let facets_json = serde_json::to_string(&facets).unwrap_or_default();
        let url = format!("https://api.modrinth.com/v2/search?query={}&limit=25&facets={}", urlencoding::encode(query), urlencoding::encode(&facets_json));
        if let Ok(r) = client.get(&url).header("User-Agent", "LoomLauncher/0.1.0").send().await {
            if let Ok(j) = r.json::<Value>().await {
                for h in j["hits"].as_array().cloned().unwrap_or_default() {
                    out.push(UnifiedModSearchResult {
                        id: h["project_id"].as_str().unwrap_or("").into(), slug: h["slug"].as_str().unwrap_or("").into(),
                        name: h["title"].as_str().unwrap_or("").into(), summary: h["description"].as_str().unwrap_or("").into(),
                        author: h["author"].as_str().unwrap_or("").into(), icon_url: h["icon_url"].as_str().map(String::from),
                        downloads: h["downloads"].as_u64().unwrap_or(0), provider: ProviderKind::Modrinth,
                        latest_version: h["latest_version"].as_str().map(String::from), categories: vec![], loaders: vec![], game_versions: vec![],
                        project_type: Some(kind.modrinth_type().into()),
                    });
                }
            }
        }
    }
    if provider == "all" || provider == "curseforge" {
        let mut url = format!("https://api.curseforge.com/v1/mods/search?gameId=432&classId={}&pageSize=30&sortField=2&sortOrder=desc", kind.curseforge_class());
        if !query.trim().is_empty() { url.push_str(&format!("&searchFilter={}", urlencoding::encode(query.trim()))); }
        if !mc_version.is_empty() { url.push_str(&format!("&gameVersion={}", urlencoding::encode(mc_version))); }
        let key = std::env::var("CURSEFORGE_API_KEY").unwrap_or_else(|_| "$2a$10$bL4bIL5pUWqfcO7KQtnMReakwtfHbNKh6v1uTpKlzhwoueEJQnPnm".into());
        if let Ok(r) = client.get(&url).header("x-api-key", key).header("Accept", "application/json").send().await {
            if let Ok(j) = r.json::<Value>().await {
                for i in j["data"].as_array().cloned().unwrap_or_default() {
                    out.push(UnifiedModSearchResult {
                        id: i["id"].to_string(), slug: i["slug"].as_str().unwrap_or("").into(), name: i["name"].as_str().unwrap_or("").into(),
                        summary: i["summary"].as_str().unwrap_or("").into(), author: i["authors"][0]["name"].as_str().unwrap_or("Inconnu").into(),
                        icon_url: i["logo"]["url"].as_str().map(String::from), downloads: i["downloadCount"].as_u64().unwrap_or(0),
                        provider: ProviderKind::CurseForge, latest_version: None, categories: vec![], loaders: vec![], game_versions: vec![],
                        project_type: Some(kind.modrinth_type().into()),
                    });
                }
            }
        }
    }
    out.sort_by_key(|a| std::cmp::Reverse(a.downloads));
    out
}

/// Télécharge la dernière version compatible avec `mc_version` dans le dossier de l'instance et mémorise son origine.
pub async fn install(client: &reqwest::Client, instance_id: &str, kind: Kind, r: &UnifiedModSearchResult, mc_version: &str) -> Result<String, String> {
    let (filename, url) = match r.provider {
        ProviderKind::Modrinth => {
            let try_get = |with_version: bool| {
                let mut req = client.get(format!("https://api.modrinth.com/v2/project/{}/version", r.id)).header("User-Agent", "LoomLauncher/0.1.0");
                if with_version && !mc_version.is_empty() { req = req.query(&[("game_versions", serde_json::to_string(&[mc_version]).unwrap_or_default())]); }
                req
            };
            let mut list: Vec<Value> = try_get(true).send().await.map_err(|e| e.to_string())?.json().await.unwrap_or_default();
            if list.is_empty() { list = try_get(false).send().await.map_err(|e| e.to_string())?.json().await.unwrap_or_default(); }
            let v = list.first().ok_or("Aucune version disponible")?;
            let files = v["files"].as_array().cloned().unwrap_or_default();
            let f = files.iter().find(|f| f["primary"].as_bool().unwrap_or(false)).or(files.first()).ok_or("Aucun fichier pour cette version")?;
            (f["filename"].as_str().ok_or("nom de fichier absent")?.to_string(), f["url"].as_str().ok_or("URL absente")?.to_string())
        }
        _ => crate::modding::CurseForgeProvider::new().latest_file(&r.id, Some(mc_version)).await?,
    };
    if filename.contains('/') || filename.contains("..") { return Err("Nom de fichier invalide".into()); }
    let bytes = client.get(&url).timeout(std::time::Duration::from_secs(180)).send().await.map_err(|e| e.to_string())?
        .error_for_status().map_err(|e| format!("Téléchargement refusé : {e}"))?.bytes().await.map_err(|e| e.to_string())?;
    let dir = content_dir(instance_id, kind);
    let _ = std::fs::create_dir_all(&dir);
    std::fs::write(dir.join(&filename), &bytes).map_err(|e| format!("Écriture impossible : {e}"))?;
    let mut m = crate::modmeta::load(instance_id);
    let source = format!("{:?}", r.provider).to_lowercase();
    m.insert(meta_key(kind, &filename), ModMeta {
        name: r.name.clone(), summary: r.summary.clone(), icon_url: r.icon_url.clone().unwrap_or_default(),
        url: if source == "modrinth" { format!("https://modrinth.com/{}/{}", kind.modrinth_type(), r.slug) } else { format!("https://www.curseforge.com/minecraft/{}/{}", if kind == Kind::Shader { "shaders" } else { "texture-packs" }, r.slug) },
        source, project_id: r.id.clone(), author: r.author.clone(),
    });
    crate::modmeta::save(instance_id, &m);
    Ok(filename)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_keeps_archives_and_folders_only() {
        let id = format!("test-content-{}", std::process::id());
        let dir = content_dir(&id, Kind::Shader);
        std::fs::create_dir_all(dir.join("FolderPack")).unwrap();
        std::fs::write(dir.join("B.zip"), b"x").unwrap();
        std::fs::write(dir.join("B.zip.txt"), b"opts").unwrap();
        std::fs::write(dir.join("a.ZIP"), b"x").unwrap();
        assert_eq!(list(&id, Kind::Shader), vec!["a.ZIP", "B.zip", "FolderPack"]);
        delete(&id, Kind::Shader, "B.zip").unwrap();
        assert!(!dir.join("B.zip.txt").exists());
        assert!(delete(&id, Kind::Shader, "../x").is_err());
        let _ = std::fs::remove_dir_all(crate::minecraft::instance::get_instance_dir(&id));
    }

    /// Test réseau (manuel) : `cargo test live_content -- --ignored --nocapture`
    #[tokio::test]
    #[ignore]
    async fn live_content() {
        let client = reqwest::Client::builder().user_agent("LoomLauncher/0.1").build().unwrap();
        let id = format!("test-live-{}", std::process::id());
        for (kind, q) in [(Kind::Shader, "complementary"), (Kind::Resource, "faithful")] {
            for prov in ["modrinth", "curseforge"] {
                let r = search(&client, kind, q, "1.21.1", None, prov).await;
                println!("{kind:?} {prov}: {} résultats, premier = {:?}", r.len(), r.first().map(|x| x.name.clone()));
                assert!(!r.is_empty(), "{kind:?} {prov}");
                let f = install(&client, &id, kind, &r[0], "1.21.1").await;
                println!("  install -> {f:?}");
                assert!(f.is_ok());
            }
            println!("  dossier : {:?}", list(&id, kind));
        }
        let _ = std::fs::remove_dir_all(crate::minecraft::instance::get_instance_dir(&id));
    }
}
