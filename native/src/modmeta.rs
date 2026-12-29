//! Métadonnées des mods installés (nom, icône, résumé, page Modrinth/CurseForge), mises en cache dans
//! `mods_meta.json` de l'instance. Résolution : CurseForge par identifiant de projet, Modrinth par hash SHA-1 du fichier.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ModMeta {
    pub name: String,
    pub summary: String,
    pub icon_url: String,
    pub url: String,
    pub source: String, // "modrinth" | "curseforge" | "" (introuvable)
    pub project_id: String,
    pub author: String,
}

/// Clé de cache : nom de fichier sans le suffixe `.disabled`.
pub fn key(filename: &str) -> String { filename.trim_end_matches(".disabled").to_string() }

fn path(instance_id: &str) -> std::path::PathBuf { crate::minecraft::instance::get_instance_dir(instance_id).join("mods_meta.json") }

pub fn load(instance_id: &str) -> HashMap<String, ModMeta> {
    std::fs::read_to_string(path(instance_id)).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

pub fn save(instance_id: &str, m: &HashMap<String, ModMeta>) {
    if let Ok(s) = serde_json::to_string(m) { let _ = std::fs::write(path(instance_id), s); }
}

pub struct Probe { pub filename: String, pub provider: String, pub remote_id: String, pub kind: crate::content::Kind }

fn sha1_file(p: &std::path::Path) -> Option<String> {
    use sha1::{Digest, Sha1};
    let b = std::fs::read(p).ok()?;
    Some(Sha1::digest(&b).iter().map(|x| format!("{x:02x}")).collect())
}

/// Résout les mods demandés. Les mods introuvables reçoivent une entrée vide (`source` = "") pour ne pas être redemandés ;
/// en cas d'erreur réseau, rien n'est renvoyé pour eux (nouvel essai à la prochaine ouverture).
pub async fn resolve(client: &reqwest::Client, instance_id: &str, probes: Vec<Probe>) -> HashMap<String, ModMeta> {
    let mut out: HashMap<String, ModMeta> = HashMap::new();
    let mut rest: Vec<&Probe> = Vec::new();

    // 1. CurseForge : identifiant de projet connu
    let cf: Vec<&Probe> = probes.iter().filter(|p| p.provider == "curseforge" && p.remote_id.parse::<u64>().is_ok()).collect();
    if !cf.is_empty() {
        let prov = crate::modding::CurseForgeProvider::new();
        let mut by_id: HashMap<String, ModMeta> = HashMap::new();
        let mut ok = true;
        let ids: Vec<String> = { let mut v: Vec<String> = cf.iter().map(|p| p.remote_id.clone()).collect(); v.sort(); v.dedup(); v };
        for chunk in ids.chunks(50) {
            match prov.get_mods_info(chunk).await {
                Ok(list) => for m in list {
                    by_id.insert(m["id"].to_string(), ModMeta {
                        name: m["name"].as_str().unwrap_or("").into(), summary: m["summary"].as_str().unwrap_or("").into(),
                        icon_url: m["logo"]["thumbnailUrl"].as_str().or(m["logo"]["url"].as_str()).unwrap_or("").into(),
                        url: m["links"]["websiteUrl"].as_str().unwrap_or("").into(), source: "curseforge".into(),
                        project_id: m["id"].to_string(), author: m["authors"][0]["name"].as_str().unwrap_or("").into(),
                    });
                },
                Err(_) => ok = false,
            }
        }
        for p in &cf {
            match by_id.get(&p.remote_id) { Some(m) => { out.insert(crate::content::meta_key(p.kind, &p.filename), m.clone()); } None if ok => rest.push(p), None => {} }
        }
    }
    rest.extend(probes.iter().filter(|p| !(p.provider == "curseforge" && p.remote_id.parse::<u64>().is_ok())));

    // 2. Modrinth : hash SHA-1 du fichier
    if !rest.is_empty() {
        let files: Vec<(String, std::path::PathBuf)> = rest.iter().map(|p| {
            let dir = crate::content::content_dir(instance_id, p.kind);
            let a = dir.join(&p.filename);
            (crate::content::meta_key(p.kind, &p.filename), if a.exists() { a } else { dir.join(format!("{}.disabled", key(&p.filename))) })
        }).collect();
        let hashed: Vec<(String, Option<String>)> = tokio::task::spawn_blocking(move || files.into_iter().map(|(k, p)| (k, sha1_file(&p))).collect()).await.unwrap_or_default();
        let hashes: Vec<String> = hashed.iter().filter_map(|(_, h)| h.clone()).collect();
        let mut hash_ok = !hashes.is_empty();
        let mut versions = serde_json::Value::Null;
        if !hashes.is_empty() {
            match client.post("https://api.modrinth.com/v2/version_files").json(&serde_json::json!({ "hashes": hashes, "algorithm": "sha1" })).send().await {
                Ok(r) if r.status().is_success() => { versions = r.json().await.unwrap_or(serde_json::Value::Null); }
                _ => hash_ok = false,
            }
        }
        if hash_ok {
            let mut project_ids: Vec<String> = versions.as_object().map(|o| o.values().filter_map(|v| v["project_id"].as_str().map(String::from)).collect()).unwrap_or_default();
            project_ids.sort(); project_ids.dedup();
            let mut projects: HashMap<String, serde_json::Value> = HashMap::new();
            let mut proj_ok = true;
            for chunk in project_ids.chunks(100) {
                let ids = serde_json::to_string(chunk).unwrap_or_default();
                match client.get("https://api.modrinth.com/v2/projects").query(&[("ids", ids)]).send().await {
                    Ok(r) if r.status().is_success() => { for p in r.json::<Vec<serde_json::Value>>().await.unwrap_or_default() { if let Some(id) = p["id"].as_str() { projects.insert(id.to_string(), p); } } }
                    _ => proj_ok = false,
                }
            }
            if proj_ok {
                for (k, h) in &hashed {
                    let meta = h.as_ref().and_then(|h| versions.get(h)).and_then(|v| v["project_id"].as_str()).and_then(|pid| projects.get(pid)).map(|p| ModMeta {
                        name: p["title"].as_str().unwrap_or("").into(), summary: p["description"].as_str().unwrap_or("").into(),
                        icon_url: p["icon_url"].as_str().unwrap_or("").into(),
                        url: format!("https://modrinth.com/{}/{}", p["project_type"].as_str().unwrap_or("mod"), p["slug"].as_str().unwrap_or(p["id"].as_str().unwrap_or(""))),
                        source: "modrinth".into(), project_id: p["id"].as_str().unwrap_or("").into(), author: String::new(),
                    });
                    out.insert(k.clone(), meta.unwrap_or_default());
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Test réseau (manuel) : `cargo test live_resolve -- --ignored --nocapture`
    #[tokio::test]
    #[ignore]
    async fn live_resolve() {
        let client = reqwest::Client::builder().user_agent("LoomLauncher/0.1").build().unwrap();
        let id = "inst-571a6fe2c51d";
        let mods = crate::minecraft::mods::get_installed_mods(id).unwrap();
        println!("{} mods", mods.len());
        let probes: Vec<Probe> = mods.iter().take(12).map(|m| Probe { filename: m.filename.clone(), provider: m.provider.clone(), remote_id: m.remote_mod_id.clone(), kind: crate::content::Kind::Mod }).collect();
        let r = resolve(&client, id, probes).await;
        for (k, v) in &r { println!("{k} -> {} [{}] {} icon={}", v.name, v.source, v.url, !v.icon_url.is_empty()); }
        assert!(!r.is_empty());
    }
}
