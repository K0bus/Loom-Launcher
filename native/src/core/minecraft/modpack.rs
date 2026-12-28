use reqwest::Client;
use serde_json::Value;
use std::fs::{self, File};
use std::io::Read;
use std::path::Path;
use uuid::Uuid;
use zip::ZipArchive;

use crate::db::{self, ProfileModRecord};
use super::instance::{create_instance, CreateInstanceParams};
use crate::modding::providers::curseforge::CurseForgeProvider;
use crate::modding::providers::ModProvider;
use crate::modding::symlink::{create_atomic_symlink, get_mods_cache_dir};

use super::adapter::MinecraftAdapter;
use super::manifest::verify_sha1;

pub struct ModpackInstaller;

/// Métadonnées d'origine du pack, conservées dans `modpack.json` (base des mises à jour futures).
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct PackMeta {
    pub source: String,       // "modrinth" | "curseforge"
    pub project_id: String,
    pub title: String,
    pub author: String,
    pub summary: String,
    pub icon_url: String,
    pub version_id: String,
    pub version_name: String,
}

/// Résultat d'installation : id d'instance + mods qui n'ont pas pu être récupérés.
pub struct PackInstall { pub instance_id: String, pub missing: Vec<String> }

/// Écrit `modpack.json` (origine + liste des fichiers fournis par le pack) et l'icône de l'instance.
fn write_pack_meta(instance_id: &str, meta: &PackMeta, files: &[(String, String, String)]) {
    let dir = super::instance::get_instance_dir(instance_id);
    let doc = serde_json::json!({
        "meta": meta,
        // (nom de fichier, id projet, id fichier/sha1) : ce qui vient du pack ; le reste du dossier mods/ = ajouts manuels
        "files": files.iter().map(|(f, p, v)| serde_json::json!({"filename": f, "project": p, "file": v})).collect::<Vec<_>>(),
    });
    let _ = fs::write(dir.join("modpack.json"), serde_json::to_string_pretty(&doc).unwrap_or_default());
    if !meta.icon_url.is_empty() {
        if let Ok(conn) = db::open_db() {
            if let Ok(Some(mut inst)) = db::get_minecraft_instance(&conn, instance_id) {
                inst.icon = Some(meta.icon_url.clone());
                inst.cover_url = Some(meta.icon_url.clone());
                let _ = db::insert_minecraft_instance(&conn, &inst);
            }
        }
    }
}

/// Callback de progression : (étape, terminés, total).
pub type PackProgress<'a> = &'a (dyn Fn(&str, usize, usize) + Send + Sync);

impl ModpackInstaller {
    /// Installs a Modrinth modpack (`.mrpack`) from a local file archive or downloaded file
    pub async fn install_mrpack(
        client: &Client,
        archive_path: &Path,
        custom_name: Option<&str>,
        meta: &PackMeta,
        progress: PackProgress<'_>,
    ) -> Result<PackInstall, String> {
        progress("Lecture du pack", 0, 0);
        let file = File::open(archive_path)
            .map_err(|e| format!("Failed to open .mrpack file: {}", e))?;
        let mut archive = ZipArchive::new(file)
            .map_err(|e| format!("Failed to read .mrpack ZIP archive: {}", e))?;

        // 1. Read modrinth.index.json
        let mut index_file = archive
            .by_name("modrinth.index.json")
            .map_err(|_| "Invalid .mrpack: missing modrinth.index.json".to_string())?;

        let mut index_str = String::new();
        index_file
            .read_to_string(&mut index_str)
            .map_err(|e| e.to_string())?;
        drop(index_file);

        let index_json: Value = serde_json::from_str(&index_str)
            .map_err(|e| format!("Invalid JSON in modrinth.index.json: {}", e))?;

        let pack_name = custom_name.unwrap_or_else(|| {
            index_json["name"].as_str().unwrap_or("Modrinth Modpack")
        });

        let mc_version = index_json["dependencies"]["minecraft"]
            .as_str()
            .unwrap_or("1.20.1")
            .to_string();

        let mut modloader = "fabric".to_string();
        let mut loader_version = index_json["dependencies"]["fabric-loader"].as_str().map(String::from);
        for (key, name) in [("neoforge", "neoforge"), ("forge", "forge"), ("quilt-loader", "quilt")] {
            if let Some(v) = index_json["dependencies"][key].as_str() {
                modloader = name.to_string();
                loader_version = Some(v.to_string());
                break;
            }
        }

        // 2. Create Instance Directory
        let record = create_instance(CreateInstanceParams {
            name: pack_name.to_string(),
            mc_version: mc_version.clone(),
            modloader: modloader.clone(),
            loader_version: loader_version.clone(),
            min_ram_mb: None, max_ram_mb: None, java_path: None, jvm_args: None,
        })?;
        let instance_id = record.id.clone();
        let instance_dir = MinecraftAdapter::get_instance_dir(&instance_id);
        let mods_dir = instance_dir.join("mods");
        let _ = fs::create_dir_all(&mods_dir);

        // 3. Extract overrides/ folder
        for i in 0..archive.len() {
            let mut entry = archive.by_index(i).map_err(|e| e.to_string())?;
            let entry_name = entry.name().map(|n| n.to_string()).unwrap_or_default();

            if entry_name.starts_with("overrides/") && !entry.is_dir() {
                let rel_path = entry_name.trim_start_matches("overrides/");
                let dest_path = instance_dir.join(rel_path);
                if let Some(parent) = dest_path.parent() {
                    let _ = fs::create_dir_all(parent);
                }
                let mut out_file = File::create(&dest_path).map_err(|e| e.to_string())?;
                std::io::copy(&mut entry, &mut out_file).map_err(|e| e.to_string())?;
            }
        }

        // 4. Download and symlink mod files
        let cache_dir = get_mods_cache_dir();
        let conn = db::open_db().map_err(|e| e.to_string())?;


        let files: Vec<Value> = index_json["files"].as_array().cloned().unwrap_or_default();
        let total = files.len();
        progress("Téléchargement des mods", 0, total);

        // Téléchargements en parallèle (8 à la fois), avec 2 tentatives par URL.
        let sem = std::sync::Arc::new(tokio::sync::Semaphore::new(8));
        let mut set = tokio::task::JoinSet::new();
        for (idx, f) in files.iter().enumerate() {
            let path_str = f["path"].as_str().unwrap_or("").to_string();
            let sha1_str = f["hashes"]["sha1"].as_str().unwrap_or("").to_string();
            let urls: Vec<String> = f["downloads"].as_array().map(|a| a.iter().filter_map(|u| u.as_str().map(String::from)).collect()).unwrap_or_default();
            let filename = Path::new(&path_str).file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| format!("mod_{}.jar", idx));
            let cache_target = cache_dir.join(&filename);
            let (client, sem) = (client.clone(), sem.clone());
            set.spawn(async move {
                let _permit = sem.acquire_owned().await.ok();
                let mut ok = cache_target.exists() && fs::read(&cache_target).map(|b| verify_sha1(&b, &sha1_str)).unwrap_or(false);
                'urls: for url in urls.iter().filter(|_| !ok) {
                    for _ in 0..2 {
                        if let Ok(resp) = client.get(url).timeout(std::time::Duration::from_secs(120)).send().await {
                            if resp.status().is_success() {
                                if let Ok(b) = resp.bytes().await {
                                    if verify_sha1(&b, &sha1_str) { let _ = fs::write(&cache_target, &b); ok = true; break 'urls; }
                                }
                            }
                        }
                    }
                }
                (idx, path_str, sha1_str, filename, cache_target, ok)
            });
        }

        let mut done = 0usize;
        let mut failed: Vec<String> = Vec::new();
        let mut pack_files: Vec<(String, String, String)> = Vec::new();
        while let Some(res) = set.join_next().await {
            done += 1;
            progress("Téléchargement des mods", done, total);
            let Ok((idx, path_str, sha1_str, filename, cache_target, ok)) = res else { failed.push("?".into()); continue };
            if !ok || !cache_target.exists() { failed.push(filename); continue; }
            pack_files.push((path_str.clone(), String::new(), sha1_str.clone()));
            let _ = create_atomic_symlink(&cache_target, &instance_dir.join(&path_str));
            let mod_record = ProfileModRecord {
                id: format!("pmod-{}", Uuid::new_v4().simple()),
                profile_id: instance_id.clone(),
                provider: "modrinth".to_string(),
                remote_mod_id: filename.clone(),
                remote_file_id: sha1_str,
                name: filename.clone(),
                file_path: filename.clone(),
                filename,
                staged_path: None,
                load_priority: idx as i32,
                is_enabled: true,
            };
            let _ = db::insert_profile_mod(&conn, &mod_record);
        }
        if total > 0 && failed.len() == total {
            return Err(format!("Aucun des {total} mods n'a pu être téléchargé"));
        }
        write_pack_meta(&instance_id, meta, &pack_files);
        Ok(PackInstall { instance_id, missing: failed })
    }

    /// Installs a CurseForge modpack ZIP archive (manifest.json + overrides)
    pub async fn install_curseforge_pack(
        archive_path: &Path,
        custom_name: Option<&str>,
        meta: &PackMeta,
        progress: PackProgress<'_>,
    ) -> Result<PackInstall, String> {
        progress("Lecture du pack", 0, 0);
        let file = File::open(archive_path)
            .map_err(|e| format!("Failed to open CurseForge archive: {}", e))?;
        let mut archive = ZipArchive::new(file)
            .map_err(|e| format!("Failed to read CurseForge ZIP: {}", e))?;

        // 1. Read manifest.json
        let mut manifest_file = archive
            .by_name("manifest.json")
            .map_err(|_| "Invalid CurseForge pack: missing manifest.json".to_string())?;

        let mut manifest_str = String::new();
        manifest_file
            .read_to_string(&mut manifest_str)
            .map_err(|e| e.to_string())?;
        drop(manifest_file);

        let manifest_json: Value = serde_json::from_str(&manifest_str)
            .map_err(|e| format!("Invalid JSON in manifest.json: {}", e))?;

        let pack_name = custom_name.unwrap_or_else(|| {
            manifest_json["name"].as_str().unwrap_or("CurseForge Modpack")
        });

        let mc_version = manifest_json["minecraft"]["version"]
            .as_str()
            .unwrap_or("1.20.1")
            .to_string();

        let mut modloader = "forge".to_string();
        let mut loader_version: Option<String> = None;
        if let Some(loaders) = manifest_json["minecraft"]["modLoaders"].as_array() {
            if let Some(l) = loaders.first().and_then(|x| x["id"].as_str()) {
                loader_version = l.split_once('-').map(|(_, v)| v.to_string());
                if l.starts_with("fabric") {
                    modloader = "fabric".to_string();
                } else if l.starts_with("neoforge") {
                    modloader = "neoforge".to_string();
                } else if l.starts_with("quilt") {
                    modloader = "quilt".to_string();
                }
            }
        }

        // 2. Create Instance Directory
        let record = create_instance(CreateInstanceParams {
            name: pack_name.to_string(),
            mc_version: mc_version.clone(),
            modloader: modloader.clone(),
            loader_version: loader_version.clone(),
            min_ram_mb: None, max_ram_mb: None, java_path: None, jvm_args: None,
        })?;
        let instance_id = record.id.clone();
        let instance_dir = MinecraftAdapter::get_instance_dir(&instance_id);
        let mods_dir = instance_dir.join("mods");
        let _ = fs::create_dir_all(&mods_dir);

        // 3. Extract overrides/ folder
        for i in 0..archive.len() {
            let mut entry = archive.by_index(i).map_err(|e| e.to_string())?;
            let entry_name = entry.name().map(|n| n.to_string()).unwrap_or_default();

            if entry_name.starts_with("overrides/") && !entry.is_dir() {
                let rel_path = entry_name.trim_start_matches("overrides/");
                let dest_path = instance_dir.join(rel_path);
                if let Some(parent) = dest_path.parent() {
                    let _ = fs::create_dir_all(parent);
                }
                let mut out_file = File::create(&dest_path).map_err(|e| e.to_string())?;
                std::io::copy(&mut entry, &mut out_file).map_err(|e| e.to_string())?;
            }
        }

        // 4. Download and symlink files via CurseForge API
        let cf_provider = CurseForgeProvider::new();
        let cache_dir = get_mods_cache_dir();
        let conn = db::open_db().map_err(|e| e.to_string())?;


        let files: Vec<Value> = manifest_json["files"].as_array().cloned().unwrap_or_default();
        let total = files.len();
        progress("Téléchargement des mods", 0, total);

        // Chaque fichier est demandé par son identifiant exact (la liste paginée de l'API ne contient pas
        // les anciennes versions épinglées par le pack), 8 à la fois, avec 2 tentatives.
        let sem = std::sync::Arc::new(tokio::sync::Semaphore::new(8));
        let mut set = tokio::task::JoinSet::new();
        for (idx, f) in files.iter().enumerate() {
            let project_id = f["projectID"].as_i64().unwrap_or(0).to_string();
            let file_id = f["fileID"].as_i64().unwrap_or(0).to_string();
            let (prov, sem, cache_dir) = (cf_provider.clone(), sem.clone(), cache_dir.clone());
            set.spawn(async move {
                let _permit = sem.acquire_owned().await.ok();
                if project_id == "0" || file_id == "0" { return (idx, project_id, file_id, Err("identifiants invalides".to_string())); }
                let mut last = String::new();
                for _ in 0..2 {
                    match prov.get_file(&project_id, &file_id).await {
                        Ok((name, url)) => match prov.download_file(&url, &cache_dir, &name).await {
                            Ok(path) => return (idx, project_id, file_id, Ok((name, path))),
                            Err(e) => last = e,
                        },
                        Err(e) => last = e,
                    }
                }
                (idx, project_id, file_id, Err(last))
            });
        }

        let mut done = 0usize;
        let mut failed: Vec<String> = Vec::new();
        let mut pack_files: Vec<(String, String, String)> = Vec::new();
        while let Some(res) = set.join_next().await {
            done += 1;
            progress("Téléchargement des mods", done, total);
            let Ok((idx, project_id, file_id, r)) = res else { failed.push("?".into()); continue };
            let (name, cached_path) = match r {
                Ok(v) => v,
                Err(_) => { failed.push(format!("projet {project_id} / fichier {file_id}")); continue; }
            };
            let _ = create_atomic_symlink(&cached_path, &mods_dir.join(&name));
            pack_files.push((format!("mods/{name}"), project_id.clone(), file_id.clone()));
            let mod_record = ProfileModRecord {
                id: format!("pmod-{}", Uuid::new_v4().simple()),
                profile_id: instance_id.clone(),
                provider: "curseforge".to_string(),
                remote_mod_id: project_id,
                remote_file_id: file_id,
                name: name.clone(),
                file_path: name.clone(),
                filename: name,
                staged_path: None,
                load_priority: idx as i32,
                is_enabled: true,
            };
            let _ = db::insert_profile_mod(&conn, &mod_record);
        }
        if total > 0 && failed.len() == total {
            return Err(format!("Aucun des {total} mods n'a pu être téléchargé"));
        }
        write_pack_meta(&instance_id, meta, &pack_files);
        Ok(PackInstall { instance_id, missing: failed })
    }
}
