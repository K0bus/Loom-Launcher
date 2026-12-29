//! Installation et mise à jour de modpacks (Modrinth `.mrpack`, CurseForge `.zip`).
//!
//! `modpack.json` (dans le dossier de l'instance) mémorise l'origine du pack et la liste des fichiers
//! qu'il fournit : tout autre fichier de `mods/` est un ajout manuel, jamais touché par une mise à jour.

use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use uuid::Uuid;
use zip::ZipArchive;

use crate::db::{self, ProfileModRecord};
use super::instance::{create_instance, get_instance_dir, CreateInstanceParams};
use crate::modding::providers::curseforge::CurseForgeProvider;
use crate::modding::providers::ModProvider;
use crate::modding::symlink::{create_atomic_symlink, get_mods_cache_dir};

use super::adapter::MinecraftAdapter;
use super::manifest::verify_sha1;

pub struct ModpackInstaller;

/// Callback de progression : (étape, terminés, total).
pub type PackProgress<'a> = &'a (dyn Fn(&str, usize, usize) + Send + Sync);

/// Métadonnées d'origine du pack.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PackMeta {
    pub source: String, // "modrinth" | "curseforge"
    pub project_id: String,
    pub title: String,
    pub author: String,
    pub summary: String,
    pub icon_url: String,
    /// Images larges (captures du projet) pour la rotation des jaquettes.
    pub gallery: Vec<String>,
    pub version_id: String,
    pub version_name: String,
}

/// Un fichier fourni par le pack. `path` est relatif au dossier `.minecraft` (ex. `mods/x.jar`) ;
/// il est vide pour CurseForge tant que le nom n'a pas été résolu. `file` = id de fichier (CurseForge) ou sha1 (Modrinth).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PackFile {
    #[serde(alias = "filename")]
    pub path: String,
    pub project: String,
    pub file: String,
    #[serde(skip)]
    pub urls: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PackDoc {
    pub meta: PackMeta,
    pub files: Vec<PackFile>,
}

/// Résultat d'installation : id d'instance + mods qui n'ont pas pu être récupérés.
pub struct PackInstall { pub instance_id: String, pub missing: Vec<String> }

pub fn read_pack_doc(instance_id: &str) -> Option<PackDoc> {
    let s = fs::read_to_string(get_instance_dir(instance_id).join("modpack.json")).ok()?;
    serde_json::from_str(&s).ok()
}

fn write_pack_doc(instance_id: &str, doc: &PackDoc) {
    let _ = fs::write(get_instance_dir(instance_id).join("modpack.json"), serde_json::to_string_pretty(doc).unwrap_or_default());
}

fn set_instance_icon(instance_id: &str, icon_url: &str) {
    if !icon_url.is_empty() { super::instance::set_instance_art(instance_id, icon_url); }
}

/// Mémorise la galerie dans `modpack.json` (utilisé aussi pour rattraper les instances déjà installées).
pub fn set_pack_gallery(instance_id: &str, gallery: Vec<String>) {
    if let Some(mut d) = read_pack_doc(instance_id) { d.meta.gallery = gallery; write_pack_doc(instance_id, &d); }
}

/// Clé de rapprochement d'un mod entre deux versions du pack : nom de fichier sans le numéro de version
/// (`create-1.21.1-6.0.8.jar` -> `create`).
pub fn base_key(path: &str) -> String {
    let name = Path::new(path).file_name().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
    let name = name.trim_end_matches(".disabled").trim_end_matches(".jar").to_string();
    let b: Vec<char> = name.chars().collect();
    for i in 1..b.len() {
        if (b[i - 1] == '-' || b[i - 1] == '_' || b[i - 1] == '+' || b[i - 1] == ' ') && b[i].is_ascii_digit() {
            return b[..i - 1].iter().collect();
        }
    }
    name
}

// ------------------------------------------------------------------ lecture d'un pack

#[derive(Clone, Debug, Default)]
pub struct ParsedPack {
    pub name: String,
    pub mc_version: String,
    pub modloader: String,
    pub loader_version: Option<String>,
    pub files: Vec<PackFile>,
    pub override_dirs: Vec<String>,
}

fn read_zip_text(archive: &mut ZipArchive<File>, name: &str) -> Result<String, String> {
    let mut f = archive.by_name(name).map_err(|_| format!("Pack invalide : {name} introuvable"))?;
    let mut s = String::new();
    f.read_to_string(&mut s).map_err(|e| e.to_string())?;
    Ok(s)
}

pub fn parse_pack(archive_path: &Path, source: &str) -> Result<ParsedPack, String> {
    let file = File::open(archive_path).map_err(|e| format!("Impossible d'ouvrir le pack : {e}"))?;
    let mut archive = ZipArchive::new(file).map_err(|e| format!("Archive de pack illisible : {e}"))?;
    if source == "modrinth" {
        let idx: Value = serde_json::from_str(&read_zip_text(&mut archive, "modrinth.index.json")?).map_err(|e| format!("modrinth.index.json invalide : {e}"))?;
        let deps = &idx["dependencies"];
        let mut p = ParsedPack {
            name: idx["name"].as_str().unwrap_or("Modrinth Modpack").to_string(),
            mc_version: deps["minecraft"].as_str().unwrap_or("1.20.1").to_string(),
            modloader: "fabric".into(),
            loader_version: deps["fabric-loader"].as_str().map(String::from),
            override_dirs: vec!["overrides".into(), "client-overrides".into()],
            ..Default::default()
        };
        for (key, name) in [("neoforge", "neoforge"), ("forge", "forge"), ("quilt-loader", "quilt")] {
            if let Some(v) = deps[key].as_str() { p.modloader = name.into(); p.loader_version = Some(v.into()); break; }
        }
        for f in idx["files"].as_array().cloned().unwrap_or_default() {
            if f["env"]["client"].as_str() == Some("unsupported") { continue; }
            let path = f["path"].as_str().unwrap_or("").to_string();
            if path.is_empty() || path.split('/').any(|c| c == "..") { continue; }
            p.files.push(PackFile {
                path, project: String::new(), file: f["hashes"]["sha1"].as_str().unwrap_or("").to_string(),
                urls: f["downloads"].as_array().map(|a| a.iter().filter_map(|u| u.as_str().map(String::from)).collect()).unwrap_or_default(),
            });
        }
        Ok(p)
    } else {
        let m: Value = serde_json::from_str(&read_zip_text(&mut archive, "manifest.json")?).map_err(|e| format!("manifest.json invalide : {e}"))?;
        let mut p = ParsedPack {
            name: m["name"].as_str().unwrap_or("CurseForge Modpack").to_string(),
            mc_version: m["minecraft"]["version"].as_str().unwrap_or("1.20.1").to_string(),
            modloader: "forge".into(),
            override_dirs: vec![m["overrides"].as_str().unwrap_or("overrides").to_string()],
            ..Default::default()
        };
        if let Some(l) = m["minecraft"]["modLoaders"].as_array().and_then(|a| a.first()).and_then(|x| x["id"].as_str()) {
            p.loader_version = l.split_once('-').map(|(_, v)| v.to_string());
            for n in ["fabric", "neoforge", "quilt"] { if l.starts_with(n) { p.modloader = n.into(); } }
        }
        for f in m["files"].as_array().cloned().unwrap_or_default() {
            let (pid, fid) = (f["projectID"].as_i64().unwrap_or(0), f["fileID"].as_i64().unwrap_or(0));
            if pid == 0 || fid == 0 { continue; }
            p.files.push(PackFile { path: String::new(), project: pid.to_string(), file: fid.to_string(), urls: vec![] });
        }
        Ok(p)
    }
}

/// Extrait les `overrides` dans `dest` (le dossier `.minecraft`). Sans `overwrite`, un fichier existant est conservé.
/// Renvoie (écrits, conservés).
pub fn extract_overrides(archive_path: &Path, dirs: &[String], dest: &Path, overwrite: bool) -> Result<(usize, usize), String> {
    let mut archive = ZipArchive::new(File::open(archive_path).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    let (mut written, mut kept) = (0, 0);
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(|e| e.to_string())?;
        let name = entry.name().map(|n| n.to_string()).unwrap_or_default();
        if entry.is_dir() { continue; }
        let Some(rel) = dirs.iter().find_map(|d| name.strip_prefix(&format!("{d}/"))) else { continue };
        if rel.is_empty() || rel.split('/').any(|c| c == "..") { continue; }
        let target = dest.join(rel);
        if target.exists() && !overwrite { kept += 1; continue; }
        if let Some(parent) = target.parent() { let _ = fs::create_dir_all(parent); }
        let mut out = File::create(&target).map_err(|e| e.to_string())?;
        std::io::copy(&mut entry, &mut out).map_err(|e| e.to_string())?;
        written += 1;
    }
    Ok((written, kept))
}

/// Compte (nouveaux, existants) sans rien écrire.
pub fn count_overrides(archive_path: &Path, dirs: &[String], dest: &Path) -> (usize, usize) {
    let Ok(f) = File::open(archive_path) else { return (0, 0) };
    let Ok(mut archive) = ZipArchive::new(f) else { return (0, 0) };
    let (mut new, mut existing) = (0, 0);
    for i in 0..archive.len() {
        let Ok(entry) = archive.by_index(i) else { continue };
        if entry.is_dir() { continue; }
        let name = entry.name().map(|n| n.to_string()).unwrap_or_default();
        let Some(rel) = dirs.iter().find_map(|d| name.strip_prefix(&format!("{d}/"))) else { continue };
        if rel.is_empty() || rel.split('/').any(|c| c == "..") { continue; }
        if dest.join(rel).exists() { existing += 1 } else { new += 1 }
    }
    (new, existing)
}

// ------------------------------------------------------------------ téléchargement

pub struct Fetched { pub file: PackFile, pub cached: PathBuf }

/// Résout les noms de fichier CurseForge (appel direct par identifiant, 8 à la fois).
pub async fn resolve_cf_names(files: &mut [PackFile]) {
    let prov = CurseForgeProvider::new();
    let sem = std::sync::Arc::new(tokio::sync::Semaphore::new(8));
    let mut set = tokio::task::JoinSet::new();
    for (i, f) in files.iter().enumerate().filter(|(_, f)| f.path.is_empty()) {
        let (prov, sem, p, fi) = (prov.clone(), sem.clone(), f.project.clone(), f.file.clone());
        set.spawn(async move { let _g = sem.acquire_owned().await.ok(); (i, prov.get_file(&p, &fi).await) });
    }
    while let Some(Ok((i, r))) = set.join_next().await {
        if let Ok((name, _)) = r { files[i].path = format!("mods/{name}"); }
    }
}

/// Télécharge les fichiers dans le cache (8 à la fois, 2 tentatives). Renvoie (réussis, échecs lisibles).
pub async fn fetch_pack_files(client: &Client, source: &str, files: &[PackFile], progress: PackProgress<'_>) -> (Vec<Fetched>, Vec<String>) {
    let total = files.len();
    progress("Téléchargement des mods", 0, total);
    let cache_dir = get_mods_cache_dir();
    let sem = std::sync::Arc::new(tokio::sync::Semaphore::new(8));
    let mut set = tokio::task::JoinSet::new();
    if source == "modrinth" {
        for f in files.iter().cloned() {
            let (client, sem, cache_dir) = (client.clone(), sem.clone(), cache_dir.clone());
            set.spawn(async move {
                let _g = sem.acquire_owned().await.ok();
                let filename = Path::new(&f.path).file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
                let target = cache_dir.join(&filename);
                let mut ok = target.exists() && fs::read(&target).map(|b| verify_sha1(&b, &f.file)).unwrap_or(false);
                'urls: for url in f.urls.iter().filter(|_| !ok) {
                    for _ in 0..2 {
                        if let Ok(resp) = client.get(url).timeout(std::time::Duration::from_secs(120)).send().await {
                            if resp.status().is_success() {
                                if let Ok(b) = resp.bytes().await {
                                    if verify_sha1(&b, &f.file) { let _ = fs::write(&target, &b); ok = true; break 'urls; }
                                }
                            }
                        }
                    }
                }
                if ok { Ok(Fetched { file: f, cached: target }) } else { Err(filename) }
            });
        }
    } else {
        let prov = CurseForgeProvider::new();
        for f in files.iter().cloned() {
            let (prov, sem, cache_dir) = (prov.clone(), sem.clone(), cache_dir.clone());
            set.spawn(async move {
                let _g = sem.acquire_owned().await.ok();
                for _ in 0..2 {
                    if let Ok((name, url)) = prov.get_file(&f.project, &f.file).await {
                        if let Ok(path) = prov.download_file(&url, &cache_dir, &name).await {
                            let mut file = f.clone();
                            file.path = format!("mods/{name}");
                            return Ok(Fetched { file, cached: path });
                        }
                    }
                }
                Err(format!("projet {} / fichier {}", f.project, f.file))
            });
        }
    }
    let (mut ok, mut failed, mut done) = (Vec::new(), Vec::new(), 0);
    while let Some(res) = set.join_next().await {
        done += 1;
        progress("Téléchargement des mods", done, total);
        match res { Ok(Ok(f)) => ok.push(f), Ok(Err(e)) => failed.push(e), Err(_) => failed.push("?".into()) }
    }
    (ok, failed)
}

/// Lie un fichier du cache dans `.minecraft/<path>` (suffixe `.disabled` si demandé) et l'enregistre en base.
fn link_fetched(instance_id: &str, f: &Fetched, source: &str, disabled: bool, prio: i32) {
    let dir = MinecraftAdapter::get_instance_dir(instance_id);
    let mut dest = dir.join(&f.file.path);
    if disabled { dest = PathBuf::from(format!("{}.disabled", dest.display())); }
    if let Some(parent) = dest.parent() { let _ = fs::create_dir_all(parent); }
    let _ = create_atomic_symlink(&f.cached, &dest);
    let filename = Path::new(&f.file.path).file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    if let Ok(conn) = db::open_db() {
        let _ = db::insert_profile_mod(&conn, &ProfileModRecord {
            id: format!("pmod-{}", Uuid::new_v4().simple()),
            profile_id: instance_id.to_string(),
            provider: source.to_string(),
            remote_mod_id: if f.file.project.is_empty() { filename.clone() } else { f.file.project.clone() },
            remote_file_id: f.file.file.clone(),
            name: filename.clone(), file_path: filename.clone(), filename,
            staged_path: None, load_priority: prio, is_enabled: !disabled,
        });
    }
}

fn forget_mod_records(instance_id: &str, filename: &str) {
    if let Ok(conn) = db::open_db() {
        for m in db::get_profile_mods(&conn, instance_id).unwrap_or_default() {
            if m.filename == filename || m.filename == format!("{filename}.disabled") { let _ = db::delete_profile_mod(&conn, instance_id, &m.id); }
        }
    }
}

// ------------------------------------------------------------------ installation

impl ModpackInstaller {
    /// Installe un pack depuis son archive (`.mrpack` pour Modrinth, `.zip` pour CurseForge).
    pub async fn install(client: &Client, archive_path: &Path, custom_name: Option<&str>, meta: &PackMeta, progress: PackProgress<'_>) -> Result<PackInstall, String> {
        progress("Lecture du pack", 0, 0);
        let parsed = parse_pack(archive_path, &meta.source)?;
        let record = create_instance(CreateInstanceParams {
            name: custom_name.unwrap_or(&parsed.name).to_string(),
            mc_version: parsed.mc_version.clone(),
            modloader: parsed.modloader.clone(),
            loader_version: parsed.loader_version.clone(),
            min_ram_mb: None, max_ram_mb: None, java_path: None, jvm_args: None,
        })?;
        let id = record.id.clone();
        let dir = MinecraftAdapter::get_instance_dir(&id);
        let _ = fs::create_dir_all(dir.join("mods"));
        extract_overrides(archive_path, &parsed.override_dirs, &dir, true)?;

        let total = parsed.files.len();
        let (fetched, failed) = fetch_pack_files(client, &meta.source, &parsed.files, progress).await;
        if total > 0 && fetched.is_empty() { return Err(format!("Aucun des {total} mods n'a pu être téléchargé")); }
        let mut files = Vec::new();
        for (i, f) in fetched.iter().enumerate() {
            link_fetched(&id, f, &meta.source, false, i as i32);
            files.push(f.file.clone());
        }
        write_pack_doc(&id, &PackDoc { meta: meta.clone(), files });
        set_instance_icon(&id, &meta.icon_url);
        Ok(PackInstall { instance_id: id, missing: failed })
    }

    pub async fn install_mrpack(client: &Client, archive_path: &Path, custom_name: Option<&str>, meta: &PackMeta, progress: PackProgress<'_>) -> Result<PackInstall, String> {
        let mut m = meta.clone(); m.source = "modrinth".into();
        Self::install(client, archive_path, custom_name, &m, progress).await
    }

    pub async fn install_curseforge_pack(archive_path: &Path, custom_name: Option<&str>, meta: &PackMeta, progress: PackProgress<'_>) -> Result<PackInstall, String> {
        let mut m = meta.clone(); m.source = "curseforge".into();
        Self::install(&Client::new(), archive_path, custom_name, &m, progress).await
    }
}

// ------------------------------------------------------------------ mise à jour

/// Aperçu d'une mise à jour : rien n'est modifié tant que `apply_update` n'est pas appelé.
#[derive(Clone, Debug, Default)]
pub struct UpdatePlan {
    pub instance_id: String,
    pub from_version: String,
    pub to_version: String,
    pub added: Vec<PackFile>,
    pub removed: Vec<PackFile>,
    pub updated: Vec<(PackFile, PackFile)>,
    /// Mods du pack qu'on ne touche pas car un ajout manuel les remplace (même mod, autre fichier).
    pub pinned: Vec<String>,
    pub manual: Vec<String>,
    pub new_overrides: usize,
    pub kept_overrides: usize,
    pub mc_change: Option<(String, String)>,
    pub loader_change: Option<(String, String)>,
    pub archive: PathBuf,
    pub parsed: ParsedPack,
    pub new_meta: PackMeta,
}

impl UpdatePlan {
    pub fn is_empty(&self) -> bool { self.added.is_empty() && self.removed.is_empty() && self.updated.is_empty() && self.new_overrides == 0 && self.mc_change.is_none() && self.loader_change.is_none() }
}

fn short(p: &str) -> String { Path::new(p).file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| p.to_string()) }

/// Fichiers de `mods/` absents de la liste du pack = ajouts manuels.
fn manual_mods(instance_id: &str, doc: &PackDoc) -> Vec<String> {
    let known: HashSet<String> = doc.files.iter().map(|f| short(&f.path)).collect();
    let Ok(rd) = fs::read_dir(MinecraftAdapter::get_instance_dir(instance_id).join("mods")) else { return vec![] };
    let mut v: Vec<String> = rd.flatten().map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| (n.ends_with(".jar") || n.ends_with(".jar.disabled")) && !known.contains(n.trim_end_matches(".disabled"))).collect();
    v.sort();
    v
}

/// Compare la liste installée avec le nouveau pack. `archive` est l'archive de la nouvelle version.
pub async fn plan_update(instance_id: &str, archive: &Path, new_meta: PackMeta) -> Result<UpdatePlan, String> {
    let doc = read_pack_doc(instance_id).ok_or("Cette instance n'a pas été installée depuis un modpack")?;
    let parsed = parse_pack(archive, &doc.meta.source)?;
    let cf = doc.meta.source != "modrinth";
    let key = |f: &PackFile| if cf { f.project.clone() } else { base_key(&f.path) };
    let old: HashMap<String, &PackFile> = doc.files.iter().map(|f| (key(f), f)).collect();
    let new: HashMap<String, &PackFile> = parsed.files.iter().map(|f| (key(f), f)).collect();

    let mut added: Vec<PackFile> = new.iter().filter(|(k, _)| !old.contains_key(*k)).map(|(_, f)| (*f).clone()).collect();
    let removed: Vec<PackFile> = old.iter().filter(|(k, _)| !new.contains_key(*k)).map(|(_, f)| (*f).clone()).collect();
    let mut updated: Vec<(PackFile, PackFile)> = new.iter().filter_map(|(k, n)| old.get(k).filter(|o| o.file != n.file).map(|o| ((*o).clone(), (*n).clone()))).collect();

    if cf {
        // noms lisibles pour l'aperçu, uniquement pour ce qui change
        let mut names: Vec<PackFile> = added.iter().cloned().chain(updated.iter().map(|(_, n)| n.clone())).collect();
        resolve_cf_names(&mut names).await;
        let by_id: HashMap<String, String> = names.into_iter().map(|f| (f.project.clone(), f.path)).collect();
        for f in added.iter_mut() { if let Some(p) = by_id.get(&f.project) { f.path = p.clone(); } }
        for (_, n) in updated.iter_mut() { if let Some(p) = by_id.get(&n.project) { n.path = p.clone(); } }
    }

    // Ajouts manuels : ils gagnent sur le pack s'ils concernent le même mod.
    let manual = manual_mods(instance_id, &doc);
    let manual_keys: HashSet<String> = manual.iter().map(|m| base_key(m)).collect();
    let mut pinned = Vec::new();
    added.retain(|f| { let hit = !f.path.is_empty() && manual_keys.contains(&base_key(&f.path)); if hit { pinned.push(short(&f.path)); } !hit });
    updated.retain(|(_, n)| { let hit = !n.path.is_empty() && manual_keys.contains(&base_key(&n.path)); if hit { pinned.push(short(&n.path)); } !hit });
    let sort_p = |v: &mut Vec<PackFile>| v.sort_by_key(|f| short(&f.path).to_lowercase());
    sort_p(&mut added);
    let mut removed = removed; sort_p(&mut removed);
    updated.sort_by_key(|(o, _)| short(&o.path).to_lowercase());
    pinned.sort();

    let conn = db::open_db().map_err(|e| e.to_string())?;
    let inst = db::get_minecraft_instance(&conn, instance_id).map_err(|e| e.to_string())?.ok_or("Instance introuvable")?;
    let mc_change = (inst.mc_version != parsed.mc_version).then(|| (inst.mc_version.clone(), parsed.mc_version.clone()));
    let cur_loader = format!("{} {}", inst.modloader, inst.loader_version.clone().unwrap_or_default()).trim().to_string();
    let new_loader = format!("{} {}", parsed.modloader, parsed.loader_version.clone().unwrap_or_default()).trim().to_string();
    let loader_change = (cur_loader != new_loader).then_some((cur_loader, new_loader));
    let (new_overrides, kept_overrides) = count_overrides(archive, &parsed.override_dirs, &MinecraftAdapter::get_instance_dir(instance_id));

    Ok(UpdatePlan {
        instance_id: instance_id.to_string(), from_version: doc.meta.version_name.clone(), to_version: new_meta.version_name.clone(),
        added, removed, updated, pinned, manual, new_overrides, kept_overrides, mc_change, loader_change,
        archive: archive.to_path_buf(), parsed, new_meta,
    })
}

/// Applique un aperçu validé. Renvoie les mods qui n'ont pas pu être téléchargés (l'ancienne version est alors conservée).
pub async fn apply_update(client: &Client, plan: &UpdatePlan, progress: PackProgress<'_>) -> Result<Vec<String>, String> {
    let id = &plan.instance_id;
    let doc = read_pack_doc(id).ok_or("modpack.json introuvable")?;
    let source = doc.meta.source.clone();
    let dir = MinecraftAdapter::get_instance_dir(id);
    // instantané pour un éventuel retour en arrière manuel
    let _ = fs::copy(get_instance_dir(id).join("modpack.json"), get_instance_dir(id).join("modpack.prev.json"));

    let to_fetch: Vec<PackFile> = plan.added.iter().cloned().chain(plan.updated.iter().map(|(_, n)| n.clone())).collect();
    let (fetched, failed) = fetch_pack_files(client, &source, &to_fetch, progress).await;
    let fetched_by_key: HashMap<String, Fetched> = fetched.into_iter().map(|f| (if source == "modrinth" { base_key(&f.file.path) } else { f.file.project.clone() }, f)).collect();
    let key = |f: &PackFile| if source == "modrinth" { base_key(&f.path) } else { f.project.clone() };

    progress("Application des changements", 0, 0);
    let mut files: Vec<PackFile> = doc.files.clone();
    let remove_file = |path: &str| -> bool {
        let p = dir.join(path);
        let dis = PathBuf::from(format!("{}.disabled", p.display()));
        let was_disabled = dis.symlink_metadata().is_ok();
        let _ = fs::remove_file(&p); let _ = fs::remove_file(&dis);
        forget_mod_records(id, &short(path));
        was_disabled
    };

    for r in &plan.removed {
        remove_file(&r.path);
        files.retain(|f| f.path != r.path);
    }
    for (old, new) in &plan.updated {
        let Some(f) = fetched_by_key.get(&key(new)) else { continue }; // téléchargement raté : on garde l'ancien
        let disabled = remove_file(&old.path);
        link_fetched(id, f, &source, disabled, 0);
        files.retain(|x| x.path != old.path);
        files.push(f.file.clone());
    }
    for a in &plan.added {
        let Some(f) = fetched_by_key.get(&key(a)) else { continue };
        link_fetched(id, f, &source, false, 0);
        files.push(f.file.clone());
    }

    // Configs : on ajoute les nouveaux fichiers sans jamais écraser ceux de l'utilisateur.
    extract_overrides(&plan.archive, &plan.parsed.override_dirs, &dir, false)?;

    // Version de Minecraft / loader si le pack l'impose.
    if plan.mc_change.is_some() || plan.loader_change.is_some() {
        let conn = db::open_db().map_err(|e| e.to_string())?;
        if let Some(mut inst) = db::get_minecraft_instance(&conn, id).map_err(|e| e.to_string())? {
            inst.mc_version = plan.parsed.mc_version.clone();
            inst.modloader = plan.parsed.modloader.clone();
            inst.loader_version = plan.parsed.loader_version.clone();
            db::insert_minecraft_instance(&conn, &inst).map_err(|e| e.to_string())?;
            let cfg = get_instance_dir(id).join("instance.json");
            if let Ok(mut v) = fs::read_to_string(&cfg).map_err(|e| e.to_string()).and_then(|s| serde_json::from_str::<Value>(&s).map_err(|e| e.to_string())) {
                v["mc_version"] = inst.mc_version.clone().into();
                v["modloader"] = inst.modloader.clone().into();
                v["loader_version"] = inst.loader_version.clone().map(Value::from).unwrap_or(Value::Null);
                let _ = fs::write(cfg, serde_json::to_string_pretty(&v).unwrap_or_default());
            }
        }
    }

    let mut meta = plan.new_meta.clone();
    if meta.icon_url.is_empty() { meta.icon_url = doc.meta.icon_url.clone(); }
    write_pack_doc(id, &PackDoc { meta, files });
    Ok(failed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base_key_strips_version_suffix() {
        assert_eq!(base_key("mods/create-1.21.1-6.0.8.jar"), "create");
        assert_eq!(base_key("mods/Create-1.21.1-6.0.8.jar.disabled"), "create");
        assert_eq!(base_key("mods/jei_1.21-19.0.jar"), "jei");
        assert_eq!(base_key("mods/mekanism-generators-1.20.jar"), "mekanism-generators");
        assert_eq!(base_key("mods/nover.jar"), "nover");
    }

    fn tmp_pack(name: &str, index: &str, extra: &[(&str, &str)]) -> PathBuf {
        use std::io::Write;
        let d = std::env::temp_dir().join(format!("loom-pack-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        let path = d.join("pack.zip");
        let mut z = zip::ZipWriter::new(File::create(&path).unwrap());
        let opt = zip::write::SimpleFileOptions::default();
        z.start_file("modrinth.index.json", opt).unwrap();
        z.write_all(index.as_bytes()).unwrap();
        for (n, c) in extra { z.start_file(*n, opt).unwrap(); z.write_all(c.as_bytes()).unwrap(); }
        z.finish().unwrap();
        path
    }

    #[test]
    fn mrpack_parse_and_overrides_never_clobber_user_files() {
        let idx = r#"{"name":"P","dependencies":{"minecraft":"1.21.1","neoforge":"21.1.5"},
          "files":[{"path":"mods/a-1.0.jar","hashes":{"sha1":"x"},"downloads":["http://u"],"env":{"client":"required"}},
                   {"path":"mods/srv-1.0.jar","hashes":{"sha1":"y"},"downloads":[],"env":{"client":"unsupported"}}]}"#;
        let pack = tmp_pack("mr", idx, &[("overrides/config/a.toml", "new"), ("overrides/config/b.toml", "b")]);
        let p = parse_pack(&pack, "modrinth").unwrap();
        assert_eq!((p.modloader.as_str(), p.loader_version.as_deref(), p.files.len()), ("neoforge", Some("21.1.5"), 1));
        let dest = pack.parent().unwrap().join("mc");
        fs::create_dir_all(dest.join("config")).unwrap();
        fs::write(dest.join("config/a.toml"), "user").unwrap();
        assert_eq!(count_overrides(&pack, &p.override_dirs, &dest), (1, 1));
        assert_eq!(extract_overrides(&pack, &p.override_dirs, &dest, false).unwrap(), (1, 1));
        assert_eq!(fs::read_to_string(dest.join("config/a.toml")).unwrap(), "user", "la config de l'utilisateur est conservée");
        assert_eq!(fs::read_to_string(dest.join("config/b.toml")).unwrap(), "b");
    }

    #[test]
    fn pack_doc_reads_legacy_filename_key() {
        let d: PackDoc = serde_json::from_str(r#"{"meta":{"source":"curseforge"},"files":[{"filename":"mods/a.jar","project":"1","file":"2"}]}"#).unwrap();
        assert_eq!(d.files[0].path, "mods/a.jar");
    }
}
