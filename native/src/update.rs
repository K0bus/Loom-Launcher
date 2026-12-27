//! Mise à jour automatique.
//!
//! - Installation par paquet (`dnf` / `apt`, binaire sous `/usr`) : la mise à jour est assurée par le
//!   gestionnaire de paquets (dépôts COPR / APT du projet) ; l'application se contente de la signaler.
//! - AppImage ou binaire portable : téléchargement de la release GitHub, vérification SHA-256
//!   (`SHA256SUMS`), puis remplacement atomique de l'exécutable.

use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::io::Write;
use std::path::{Path, PathBuf};

const REPO: &str = "K0bus/Loom-Launcher";
pub const CURRENT: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallKind {
    /// Installé par dnf/apt (ou autre gestionnaire) : on ne touche pas aux fichiers système.
    Package,
    AppImage(PathBuf),
    Portable(PathBuf),
}

#[derive(Debug, Clone, Deserialize)]
#[allow(dead_code)]
pub struct Asset {
    pub name: String,
    pub browser_download_url: String,
    #[serde(default)]
    pub size: u64,
}

#[derive(Debug, Clone, Deserialize)]
#[allow(dead_code)]
pub struct Release {
    pub tag_name: String,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub assets: Vec<Asset>,
}

impl Release {
    pub fn version(&self) -> &str { self.tag_name.trim_start_matches('v') }
}

/// « 1.2.3 », « v1.2.3 », « 1.2.3-rc1 » → (1, 2, 3). Les suffixes de pré-version sont ignorés.
pub fn parse_version(v: &str) -> Option<(u64, u64, u64)> {
    let core = v.trim().trim_start_matches('v').split(['-', '+']).next()?;
    let mut it = core.split('.');
    let p = |s: Option<&str>| s.and_then(|x| x.parse::<u64>().ok());
    Some((p(it.next())?, p(it.next()).unwrap_or(0), p(it.next()).unwrap_or(0)))
}

pub fn is_newer(candidate: &str, current: &str) -> bool {
    match (parse_version(candidate), parse_version(current)) {
        (Some(a), Some(b)) => a > b,
        _ => false,
    }
}

/// Détermine comment l'application a été installée.
pub fn detect_install_kind(exe: &Path, appimage_env: Option<&str>) -> InstallKind {
    if let Some(a) = appimage_env.filter(|a| !a.is_empty()) {
        return InstallKind::AppImage(PathBuf::from(a));
    }
    if exe.starts_with("/usr") || exe.starts_with("/opt") || exe.starts_with("/app") {
        return InstallKind::Package;
    }
    InstallKind::Portable(exe.to_path_buf())
}

pub fn current_install_kind() -> InstallKind {
    let exe = std::env::current_exe().unwrap_or_default();
    detect_install_kind(&exe, std::env::var("APPIMAGE").ok().as_deref())
}

/// Fichier de la release à utiliser pour ce type d'installation.
pub fn pick_asset<'a>(rel: &'a Release, kind: &InstallKind) -> Option<&'a Asset> {
    let v = rel.version();
    let want = match kind {
        InstallKind::AppImage(_) => format!("Loom_Launcher-{v}-x86_64.AppImage"),
        InstallKind::Portable(_) => format!("loom-launcher-{v}-linux-x86_64"),
        InstallKind::Package => return None,
    };
    rel.assets.iter().find(|a| a.name == want)
}

/// Extrait le SHA-256 d'un fichier depuis le contenu d'un `SHA256SUMS` (« <hash>  <nom> »).
pub fn checksum_for(sums: &str, name: &str) -> Option<String> {
    sums.lines().find_map(|l| {
        let mut it = l.split_whitespace();
        let (h, n) = (it.next()?, it.next()?.trim_start_matches('*'));
        (n == name && h.len() == 64).then(|| h.to_lowercase())
    })
}

pub fn sha256_hex(data: &[u8]) -> String {
    Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect()
}

/// Commande à proposer à l'utilisateur quand la mise à jour passe par le gestionnaire de paquets.
pub fn package_hint() -> &'static str {
    if Path::new("/usr/bin/dnf").exists() { "sudo dnf upgrade loom-launcher" }
    else if Path::new("/usr/bin/apt").exists() { "sudo apt update && sudo apt install --only-upgrade loom-launcher" }
    else { "mettez à jour le paquet loom-launcher avec votre gestionnaire de paquets" }
}

/// Dernière release publiée (les brouillons et pré-versions sont exclus par l'API).
pub async fn latest(client: &reqwest::Client) -> Result<Release, String> {
    let url = format!("https://api.github.com/repos/{REPO}/releases/latest");
    let r = client.get(url).header("Accept", "application/vnd.github+json").send().await.map_err(|e| e.to_string())?;
    if !r.status().is_success() { return Err(format!("GitHub a répondu HTTP {}", r.status())); }
    r.json::<Release>().await.map_err(|e| e.to_string())
}

/// Release plus récente que la version en cours, si elle existe.
pub async fn check(client: &reqwest::Client) -> Result<Option<Release>, String> {
    let rel = latest(client).await?;
    Ok(is_newer(rel.version(), CURRENT).then_some(rel))
}

async fn download(client: &reqwest::Client, url: &str) -> Result<Vec<u8>, String> {
    let r = client.get(url).send().await.map_err(|e| e.to_string())?;
    if !r.status().is_success() { return Err(format!("Téléchargement : HTTP {}", r.status())); }
    r.bytes().await.map(|b| b.to_vec()).map_err(|e| e.to_string())
}

/// Remplace `target` par `data` de façon atomique (fichier temporaire voisin puis `rename`).
/// Sous Linux, renommer par-dessus un exécutable en cours d'exécution est autorisé.
pub fn replace_executable(target: &Path, data: &[u8]) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let tmp = target.with_extension("update-tmp");
    let write = || -> std::io::Result<()> {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(data)?;
        f.sync_all()?;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755))?;
        std::fs::rename(&tmp, target)
    };
    write().map_err(|e| { let _ = std::fs::remove_file(&tmp); format!("Remplacement de {} impossible : {e}", target.display()) })
}

/// Télécharge, vérifie et installe la release. Retourne la version installée.
pub async fn apply(client: &reqwest::Client, rel: &Release, kind: &InstallKind) -> Result<String, String> {
    let target = match kind {
        InstallKind::AppImage(p) | InstallKind::Portable(p) => p.clone(),
        InstallKind::Package => return Err(format!("Mise à jour via le gestionnaire de paquets : {}", package_hint())),
    };
    let asset = pick_asset(rel, kind).ok_or("Aucun fichier compatible dans cette release")?;
    let sums_asset = rel.assets.iter().find(|a| a.name == "SHA256SUMS").ok_or("SHA256SUMS absent de la release : mise à jour refusée")?;
    let sums = String::from_utf8(download(client, &sums_asset.browser_download_url).await?).map_err(|e| e.to_string())?;
    let expected = checksum_for(&sums, &asset.name).ok_or("Somme de contrôle introuvable pour ce fichier")?;
    let data = download(client, &asset.browser_download_url).await?;
    if sha256_hex(&data) != expected { return Err("Somme de contrôle invalide : mise à jour annulée".into()); }
    replace_executable(&target, &data)?;
    Ok(rel.version().to_string())
}

/// Libellé lisible du mode d'installation détecté.
pub fn kind_label(kind: &InstallKind) -> &'static str {
    match kind {
        InstallKind::Package => "Paquet système (dnf / apt)",
        InstallKind::AppImage(_) => "AppImage",
        InstallKind::Portable(_) => "Binaire portable",
    }
}

/// Premières lignes utiles des notes de version (titres Markdown et lignes vides ignorés,
/// puces conservées), tronquées à `max_lines` lignes et `max_chars` caractères.
pub fn notes_excerpt(body: &str, max_lines: usize, max_chars: usize) -> String {
    let mut out = String::new();
    for l in body.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).take(max_lines) {
        if !out.is_empty() { out.push('\n'); }
        out.push_str(l);
    }
    if out.chars().count() > max_chars {
        out = out.chars().take(max_chars).collect::<String>().trim_end().to_string() + "…";
    }
    out
}

// ---- Cadence : au plus une vérification par jour ----

fn stamp_path() -> PathBuf {
    dirs::data_local_dir().unwrap_or_else(|| PathBuf::from(".")).join("loom").join("last_update_check")
}

pub fn due(now: i64) -> bool {
    std::fs::read_to_string(stamp_path()).ok().and_then(|s| s.trim().parse::<i64>().ok()).map(|t| now - t >= 86_400).unwrap_or(true)
}

pub fn mark_checked(now: i64) {
    let p = stamp_path();
    if let Some(d) = p.parent() { let _ = std::fs::create_dir_all(d); }
    let _ = std::fs::write(p, now.to_string());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rel(tag: &str, names: &[&str]) -> Release {
        Release {
            tag_name: tag.into(),
            body: String::new(),
            assets: names.iter().map(|n| Asset { name: (*n).into(), browser_download_url: format!("https://x/{n}"), size: 1 }).collect(),
        }
    }

    #[test]
    fn versions_compare_numerically() {
        assert!(is_newer("0.1.10", "0.1.9"));
        assert!(is_newer("v0.2.0", "0.1.99"));
        assert!(!is_newer("0.1.2", "0.1.2"));
        assert!(!is_newer("0.1.1", "0.1.2"));
        assert!(!is_newer("garbage", "0.1.2"));
        assert_eq!(parse_version("1.2.3-rc1"), Some((1, 2, 3)));
    }

    #[test]
    fn install_kind_detection() {
        assert_eq!(detect_install_kind(Path::new("/usr/bin/loom-launcher"), None), InstallKind::Package);
        assert_eq!(detect_install_kind(Path::new("/tmp/.mount_x/usr/bin/loom"), Some("/home/u/Loom.AppImage")), InstallKind::AppImage("/home/u/Loom.AppImage".into()));
        assert_eq!(detect_install_kind(Path::new("/home/u/bin/loom"), None), InstallKind::Portable("/home/u/bin/loom".into()));
        assert_eq!(detect_install_kind(Path::new("/home/u/bin/loom"), Some("")), InstallKind::Portable("/home/u/bin/loom".into()));
    }

    #[test]
    fn asset_selection_follows_install_kind() {
        let r = rel("v0.3.0", &["Loom_Launcher-0.3.0-x86_64.AppImage", "loom-launcher-0.3.0-linux-x86_64", "SHA256SUMS"]);
        assert_eq!(pick_asset(&r, &InstallKind::AppImage("/a".into())).unwrap().name, "Loom_Launcher-0.3.0-x86_64.AppImage");
        assert_eq!(pick_asset(&r, &InstallKind::Portable("/a".into())).unwrap().name, "loom-launcher-0.3.0-linux-x86_64");
        assert!(pick_asset(&r, &InstallKind::Package).is_none());
    }

    #[test]
    fn kind_labels() {
        assert_eq!(kind_label(&InstallKind::AppImage("/a".into())), "AppImage");
        assert!(kind_label(&InstallKind::Package).contains("dnf"));
        assert_eq!(kind_label(&InstallKind::Portable("/a".into())), "Binaire portable");
    }

    #[test]
    fn notes_excerpt_skips_headings_and_truncates() {
        let body = "## Changelog\n\n- one\n- two\n\n### Fixes\n- three\n- four";
        assert_eq!(notes_excerpt(body, 3, 100), "- one\n- two\n- three");
        assert_eq!(notes_excerpt("", 5, 100), "");
        assert_eq!(notes_excerpt("abcdefghij", 5, 4), "abcd…");
    }

    #[test]
    fn checksum_lookup_and_hash() {
        let h = sha256_hex(b"abc");
        assert_eq!(h, "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        let sums = format!("{h}  file-a\n{}  *file-b\nbad  file-c\n", "0".repeat(64));
        assert_eq!(checksum_for(&sums, "file-a").as_deref(), Some(h.as_str()));
        assert!(checksum_for(&sums, "file-b").is_some());
        assert!(checksum_for(&sums, "file-c").is_none());
        assert!(checksum_for(&sums, "absent").is_none());
    }

    #[test]
    fn executable_is_replaced_atomically_and_executable() {
        use std::os::unix::fs::PermissionsExt;
        let d = std::env::temp_dir().join(format!("loom-upd-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let t = d.join("loom");
        std::fs::write(&t, b"old").unwrap();
        replace_executable(&t, b"new").unwrap();
        assert_eq!(std::fs::read(&t).unwrap(), b"new");
        assert_eq!(std::fs::metadata(&t).unwrap().permissions().mode() & 0o111, 0o111);
        assert!(!t.with_extension("update-tmp").exists());
        let _ = std::fs::remove_dir_all(&d);
    }
}
