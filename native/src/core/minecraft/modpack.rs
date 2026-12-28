use reqwest::Client;
use serde_json::Value;
use std::fs::{self, File};
use std::io::Read;
use std::path::Path;
use uuid::Uuid;
use zip::ZipArchive;

use crate::db::{self, GameProfileRecord, ProfileModRecord};
use crate::modding::providers::curseforge::CurseForgeProvider;
use crate::modding::providers::ModProvider;
use crate::modding::symlink::{create_atomic_symlink, get_mods_cache_dir};

use super::adapter::MinecraftAdapter;
use super::manifest::verify_sha1;

pub struct ModpackInstaller;

/// Callback de progression : (étape, terminés, total).
pub type PackProgress<'a> = &'a (dyn Fn(&str, usize, usize) + Send + Sync);

impl ModpackInstaller {
    /// Installs a Modrinth modpack (`.mrpack`) from a local file archive or downloaded file
    pub async fn install_mrpack(
        client: &Client,
        archive_path: &Path,
        custom_name: Option<&str>,
        progress: PackProgress<'_>,
    ) -> Result<String, String> {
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
        if index_json["dependencies"]["neoforge"].is_string() {
            modloader = "neoforge".to_string();
        } else if index_json["dependencies"]["forge"].is_string() {
            modloader = "forge".to_string();
        } else if index_json["dependencies"]["quilt-loader"].is_string() {
            modloader = "quilt".to_string();
        }

        // 2. Create Instance Directory
        let instance_id = format!("inst-{}", Uuid::new_v4().simple());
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

        let profile_record = GameProfileRecord {
            id: instance_id.clone(),
            game_id: "minecraft".to_string(),
            name: pack_name.to_string(),
            game_version: mc_version.clone(),
            modloader: Some(modloader.clone()),
            deployment_path: None,
            created_at: chrono::Utc::now().timestamp(),
        };
        db::insert_profile(&conn, &profile_record).map_err(|e| e.to_string())?;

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
        let mut failed = 0usize;
        while let Some(res) = set.join_next().await {
            done += 1;
            progress("Téléchargement des mods", done, total);
            let Ok((idx, path_str, sha1_str, filename, cache_target, ok)) = res else { failed += 1; continue };
            if !ok || !cache_target.exists() { failed += 1; continue; }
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
        if total > 0 && failed == total {
            return Err(format!("Aucun des {total} mods n'a pu être téléchargé"));
        }
        if failed > 0 {
            progress(&format!("Terminé ({failed} mod(s) ignoré(s))"), total, total);
        }

        Ok(instance_id)
    }

    /// Installs a CurseForge modpack ZIP archive (manifest.json + overrides)
    pub async fn install_curseforge_pack(
        archive_path: &Path,
        custom_name: Option<&str>,
        progress: PackProgress<'_>,
    ) -> Result<String, String> {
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
        if let Some(loaders) = manifest_json["minecraft"]["modLoaders"].as_array() {
            if let Some(l) = loaders.first().and_then(|x| x["id"].as_str()) {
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
        let instance_id = format!("inst-{}", Uuid::new_v4().simple());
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

        let profile_record = GameProfileRecord {
            id: instance_id.clone(),
            game_id: "minecraft".to_string(),
            name: pack_name.to_string(),
            game_version: mc_version.clone(),
            modloader: Some(modloader.clone()),
            deployment_path: None,
            created_at: chrono::Utc::now().timestamp(),
        };
        db::insert_profile(&conn, &profile_record).map_err(|e| e.to_string())?;

        if let Some(files) = manifest_json["files"].as_array() {
            let total = files.len();
            progress("Téléchargement des mods", 0, total);
            for (idx, f) in files.iter().enumerate() {
                progress("Téléchargement des mods", idx, total);
                let project_id = f["projectID"].as_i64().unwrap_or(0).to_string();
                let file_id = f["fileID"].as_i64().unwrap_or(0).to_string();

                if project_id == "0" || file_id == "0" {
                    continue;
                }

                // Query CurseForge file info
                if let Ok(versions) = cf_provider.get_versions(&project_id, None, None).await {
                    if let Some(v) = versions.iter().find(|x| x.id == file_id) {
                        if let Some(f_info) = v.files.first() {
                            if let Ok(cached_path) = cf_provider
                                .download_file(&f_info.url, &cache_dir, &f_info.filename)
                                .await
                            {
                                let link_target = mods_dir.join(&f_info.filename);
                                let _ = create_atomic_symlink(&cached_path, &link_target);

                                let mod_record = ProfileModRecord {
                                    id: format!("pmod-{}", Uuid::new_v4().simple()),
                                    profile_id: instance_id.clone(),
                                    provider: "curseforge".to_string(),
                                    remote_mod_id: project_id.clone(),
                                    remote_file_id: file_id.clone(),
                                    name: f_info.filename.clone(),
                                    file_path: f_info.filename.clone(),
                                    filename: f_info.filename.clone(),
                                    staged_path: None,
                                    load_priority: idx as i32,
                                    is_enabled: true,
                                };
                                let _ = db::insert_profile_mod(&conn, &mod_record);
                            }
                        }
                    }
                }
            }
        }

        Ok(instance_id)
    }
}
