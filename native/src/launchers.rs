//! Détection (lecture seule) des lanceurs de boutiques installés : Steam, Battle.net, Epic, GOG.
//! Rien n'est installé, téléchargé ni lancé. Toute la logique passe par des fonctions pures qui
//! prennent leurs racines en paramètre (`Env`), donc testables sur des dossiers temporaires.

use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Launcher { Steam, BattleNet, Epic, Gog }

impl Launcher {
    pub fn from_label(s: &str) -> Option<Self> {
        [Launcher::Steam, Launcher::BattleNet, Launcher::Epic, Launcher::Gog].into_iter().find(|l| l.label() == s)
    }
    pub fn label(self) -> &'static str {
        match self { Launcher::Steam => "Steam", Launcher::BattleNet => "Battle.net", Launcher::Epic => "Epic Games", Launcher::Gog => "GOG" }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallMethod { NativePackage, Flatpak, AppImage, WinePrefix(PathBuf), Manual(PathBuf), None }

impl InstallMethod {
    pub fn label(&self) -> &'static str {
        match self {
            InstallMethod::NativePackage => "Paquet natif",
            InstallMethod::Flatpak => "Flatpak",
            InstallMethod::AppImage => "AppImage",
            InstallMethod::WinePrefix(_) => "Préfixe Wine",
            InstallMethod::Manual(_) => "Manuel",
            InstallMethod::None => "Aucune",
        }
    }
}

#[derive(Debug, Clone)]
pub struct LauncherStatus {
    pub launcher: Launcher,
    pub installed: bool,
    pub method: InstallMethod,
    pub version: Option<String>,
    pub path: Option<PathBuf>,
    pub notes: Vec<String>,
}

impl LauncherStatus {
    fn missing(launcher: Launcher) -> Self {
        Self { launcher, installed: false, method: InstallMethod::None, version: None, path: None, notes: Vec::new() }
    }
}

/// Racines injectables : tout accès au système de fichiers passe par elles.
#[derive(Debug, Clone, Default)]
pub struct Env {
    pub home: PathBuf,
    /// Dossiers d'exécutables (PATH + /usr/bin…).
    pub bin_dirs: Vec<PathBuf>,
    /// Racines Flatpak système (`/var/lib/flatpak`).
    pub flatpak_roots: Vec<PathBuf>,
    /// Préfixe Battle.net configuré dans la base (prioritaire), si présent.
    pub bnet_prefix_hint: Option<PathBuf>,
}

impl Env {
    /// Environnement réel de la machine (lit seulement la config Battle.net en base).
    pub fn system() -> Self {
        let home = dirs::home_dir().unwrap_or_default();
        let mut bin_dirs: Vec<PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
        for d in ["/usr/bin", "/usr/local/bin"] {
            let d = PathBuf::from(d);
            if !bin_dirs.contains(&d) { bin_dirs.push(d); }
        }
        let bnet_prefix_hint = crate::db::open_db().ok()
            .and_then(|c| crate::db::get_battlenet_config(&c).ok())
            .map(|c| PathBuf::from(c.wine_prefix_path))
            .filter(|p| !p.as_os_str().is_empty());
        Self { home, bin_dirs, flatpak_roots: vec![PathBuf::from("/var/lib/flatpak")], bnet_prefix_hint }
    }

    fn find_bin(&self, name: &str) -> Option<PathBuf> {
        self.bin_dirs.iter().map(|d| d.join(name)).find(|p| p.is_file())
    }

    fn data(&self) -> PathBuf { self.home.join(".local/share") }

    fn flatpak_dir(&self, app_id: &str) -> Option<PathBuf> {
        let user = self.home.join(".var/app").join(app_id);
        if user.is_dir() { return Some(user); }
        self.flatpak_roots.iter().map(|r| r.join("app").join(app_id)).find(|p| p.is_dir())
    }

    /// Dossiers où vivent les outils de compatibilité (GE-Proton…).
    fn compat_dirs(&self) -> Vec<PathBuf> {
        vec![
            self.data().join("Steam/compatibilitytools.d"),
            self.home.join(".steam/root/compatibilitytools.d"),
            self.home.join(".steam/steam/compatibilitytools.d"),
            self.home.join(".var/app/com.valvesoftware.Steam/.local/share/Steam/compatibilitytools.d"),
        ]
    }
}

fn dir_names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    v.sort();
    v
}

/// Versions GE-Proton installées (noms de dossiers).
pub fn find_ge_proton(env: &Env) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for d in env.compat_dirs() {
        for n in dir_names(&d) {
            if n.starts_with("GE-Proton") && !out.contains(&n) { out.push(n); }
        }
    }
    out
}

// ---------------- Steam ----------------

/// Le « version » du manifest Steam est un horodatage Unix : on l'affiche comme date de build.
fn steam_build_label(raw: &str) -> String {
    match raw.parse::<i64>().ok().filter(|t| *t > 1_000_000_000).and_then(|t| chrono::DateTime::from_timestamp(t, 0)) {
        Some(d) => format!("build du {}", d.format("%Y-%m-%d")),
        None => raw.to_string(),
    }
}

/// Version du client lue dans `package/steam_client_*.manifest` (ligne `"version" "123"`).
fn steam_version(roots: &[PathBuf]) -> Option<String> {
    for root in roots {
        let pkg = root.join("package");
        for name in dir_names(&pkg) {
            if name.starts_with("steam_client_") && name.ends_with(".manifest") {
                let text = fs::read_to_string(pkg.join(&name)).unwrap_or_default();
                for line in text.lines() {
                    let parts: Vec<&str> = line.split('"').collect();
                    if parts.len() >= 4 && parts[1] == "version" { return Some(steam_build_label(parts[3])); }
                }
            }
        }
    }
    None
}

pub fn detect_steam(env: &Env) -> LauncherStatus {
    let mut st = LauncherStatus::missing(Launcher::Steam);
    let native_roots = [env.data().join("Steam"), env.home.join(".steam/steam")];
    let flatpak = env.flatpak_dir("com.valvesoftware.Steam");
    let flatpak_root = flatpak.as_ref().map(|d| d.join(".local/share/Steam"));
    let bin = env.find_bin("steam");
    let data = native_roots.iter().find(|p| p.is_dir()).cloned();

    if let Some(b) = bin {
        st.installed = true; st.method = InstallMethod::NativePackage; st.path = Some(b);
        if flatpak.is_some() { st.notes.push("Version Flatpak également présente".into()); }
    } else if let Some(d) = data {
        st.installed = true; st.method = InstallMethod::Manual(d.clone()); st.path = Some(d);
        st.notes.push("Données Steam présentes sans exécutable `steam` dans le PATH".into());
    } else if let Some(f) = flatpak.clone() {
        st.installed = true; st.method = InstallMethod::Flatpak; st.path = Some(f);
    }
    if st.installed {
        let mut roots: Vec<PathBuf> = native_roots.to_vec();
        if let Some(r) = flatpak_root { roots.push(r); }
        // Flatpak seul : on regarde d'abord son dossier
        if st.method == InstallMethod::Flatpak { roots.reverse(); }
        st.version = steam_version(&roots);
    }
    st
}

// ---------------- Battle.net ----------------

const BNET_EXE: &str = "drive_c/Program Files (x86)/Battle.net/Battle.net.exe";
const GALAXY_EXE: &str = "drive_c/Program Files (x86)/GOG Galaxy/GalaxyClient.exe";

/// Préfixes Wine candidats, par ordre de priorité (config, Loom, jeux, Bottles, Lutris).
fn wine_prefix_candidates(env: &Env, loom_name: &str) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = Vec::new();
    if loom_name == "battlenet" {
        if let Some(h) = &env.bnet_prefix_hint { v.push(h.clone()); }
    }
    v.push(env.data().join("loom/prefixes").join(loom_name));
    v.push(env.home.join("games").join(loom_name));
    v.push(env.home.join("Games").join(loom_name));
    v.push(env.data().join("bottles/bottles/Battle-net"));
    for games in [env.home.join("Games"), env.home.join("games")] {
        for n in dir_names(&games) { v.push(games.join(n)); }
    }
    let mut seen: Vec<PathBuf> = Vec::new();
    v.retain(|p| { let keep = !seen.contains(p); seen.push(p.clone()); keep });
    v
}

pub fn detect_battlenet(env: &Env) -> LauncherStatus {
    let mut st = LauncherStatus::missing(Launcher::BattleNet);
    let cands = wine_prefix_candidates(env, "battlenet");
    if let Some(p) = cands.iter().find(|p| p.join(BNET_EXE).is_file()) {
        st.installed = true;
        st.method = InstallMethod::WinePrefix(p.clone());
        st.path = Some(p.join(BNET_EXE));
    } else if let Some(p) = cands.iter().find(|p| p.join("drive_c").is_dir()) {
        st.method = InstallMethod::WinePrefix(p.clone());
        st.notes.push(format!("Préfixe Wine présent ({}) mais Battle.net.exe est absent", p.display()));
    }
    // Runner
    let ge = find_ge_proton(env);
    if let Some(last) = ge.last() {
        st.notes.push(format!("Runner : {last}"));
    } else if let Some(w) = env.find_bin("wine") {
        st.notes.push(format!("Runner : wine système ({})", w.display()));
    } else {
        st.notes.push("Aucun runner (GE-Proton ou wine) trouvé".into());
    }
    st
}

// ---------------- Epic / GOG ----------------

fn find_appimage(env: &Env, prefix: &str) -> Option<PathBuf> {
    let dirs = [
        env.home.join("Applications"), env.home.join("AppImages"), env.home.join("Apps"),
        env.home.join("Downloads"), env.home.join(".local/bin"), env.home.join("bin"), env.home.join("Téléchargements"),
    ];
    for d in dirs {
        for n in dir_names(&d) {
            let l = n.to_lowercase();
            if l.starts_with(prefix) && l.ends_with(".appimage") { return Some(d.join(n)); }
        }
    }
    None
}

/// Heroic : exécutable natif, Flatpak ou AppImage.
fn detect_heroic(env: &Env) -> Option<(InstallMethod, PathBuf)> {
    if let Some(b) = env.find_bin("heroic") { return Some((InstallMethod::NativePackage, b)); }
    if let Some(f) = env.flatpak_dir("com.heroicgameslauncher.hgl") { return Some((InstallMethod::Flatpak, f)); }
    find_appimage(env, "heroic").map(|a| (InstallMethod::AppImage, a))
}

pub fn detect_epic(env: &Env) -> LauncherStatus {
    let mut st = LauncherStatus::missing(Launcher::Epic);
    let legendary = env.find_bin("legendary");
    let heroic = detect_heroic(env);
    match (legendary, heroic) {
        (Some(l), h) => {
            st.installed = true; st.method = InstallMethod::NativePackage; st.path = Some(l);
            if h.is_some() { st.notes.push("Heroic également présent".into()); }
        }
        (None, Some((m, p))) => {
            st.installed = true; st.method = m; st.path = Some(p);
            st.notes.push("Via Heroic uniquement (legendary absent)".into());
        }
        (None, None) => {}
    }
    st
}

pub fn detect_gog(env: &Env) -> LauncherStatus {
    let mut st = LauncherStatus::missing(Launcher::Gog);
    let minigalaxy = env.find_bin("minigalaxy");
    let mg_flatpak = env.flatpak_dir("io.github.sharkwouter.Minigalaxy");
    let gogdl = env.find_bin("gogdl");
    let heroic = detect_heroic(env);
    let galaxy = wine_prefix_candidates(env, "gog-galaxy").into_iter().find(|p| p.join(GALAXY_EXE).is_file());
    if let Some(p) = minigalaxy {
        st.installed = true; st.method = InstallMethod::NativePackage; st.path = Some(p);
    } else if let Some(f) = mg_flatpak {
        st.installed = true; st.method = InstallMethod::Flatpak; st.path = Some(f);
        st.notes.push("Minigalaxy (Flatpak)".into());
    } else if let Some(p) = gogdl {
        st.installed = true; st.method = InstallMethod::NativePackage; st.path = Some(p);
        st.notes.push("gogdl seul".into());
    } else if let Some((m, p)) = heroic {
        st.installed = true; st.method = m; st.path = Some(p);
        st.notes.push("Via Heroic".into());
    } else if let Some(p) = galaxy {
        st.installed = true; st.path = Some(p.join(GALAXY_EXE)); st.method = InstallMethod::WinePrefix(p);
        st.notes.push("GOG Galaxy sous Wine".into());
    }
    st
}

pub fn detect_all_in(env: &Env) -> Vec<LauncherStatus> {
    vec![detect_steam(env), detect_battlenet(env), detect_epic(env), detect_gog(env)]
}

/// Détection sur la machine réelle (lecture seule).
#[allow(dead_code)] // API publique ; l'UI et l'audit réutilisent un `Env` pour les conseils
pub fn detect_all() -> Vec<LauncherStatus> { detect_all_in(&Env::system()) }

// ---------------- Conseils de performance ----------------

pub fn performance_hints(env: &Env, statuses: &[LauncherStatus]) -> Vec<String> {
    let mut h = Vec::new();
    let st = |l: Launcher| statuses.iter().find(|s| s.launcher == l);
    if env.find_bin("gamemoderun").is_none() { h.push("GameMode (gamemoderun) est absent : installez `gamemode` pour de meilleures performances en jeu.".to_string()); }
    if env.find_bin("mangohud").is_none() { h.push("MangoHud est absent : installez `mangohud` pour afficher FPS et températures.".to_string()); }
    if env.find_bin("gamescope").is_none() { h.push("Gamescope est absent : installez `gamescope` pour la mise à l'échelle et le contrôle des FPS.".to_string()); }
    if env.find_bin("vulkaninfo").is_none() { h.push("vulkaninfo est absent : installez `vulkan-tools` pour vérifier les pilotes Vulkan.".to_string()); }
    if st(Launcher::Steam).is_some_and(|s| s.installed && s.method == InstallMethod::Flatpak) {
        h.push("Steam est installé en Flatpak : le paquet natif offre de meilleures performances (accès direct à GameMode, MangoHud, gamescope).".to_string());
    }
    if st(Launcher::Epic).is_some_and(|s| s.installed) && env.find_bin("legendary").is_none() {
        h.push("Epic Games passe uniquement par Heroic : installez `legendary` (CLI léger) pour une intégration plus rapide.".to_string());
    }
    if find_ge_proton(env).is_empty() {
        h.push("Aucun GE-Proton trouvé dans compatibilitytools.d : installez-en un pour Battle.net et les jeux Windows.".to_string());
    }
    h
}

/// Texte lisible du statut pour l'audit et l'UI.
pub fn describe(s: &LauncherStatus) -> String {
    let mut out = format!("{:<11} {}  [{}]", s.launcher.label(), if s.installed { "installé" } else { "absent  " }, s.method.label());
    if let Some(v) = &s.version { out.push_str(&format!(" {v}")); }
    if let Some(p) = &s.path { out.push_str(&format!("  {}", p.display())); }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("loom-launchers-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }
    fn touch(p: &Path) { fs::create_dir_all(p.parent().unwrap()).unwrap(); fs::write(p, "").unwrap(); }
    fn env(root: &Path) -> Env {
        let bin = root.join("bin");
        fs::create_dir_all(&bin).unwrap();
        Env { home: root.join("home"), bin_dirs: vec![bin], flatpak_roots: vec![root.join("flatpak")], bnet_prefix_hint: None }
    }
    fn bin(e: &Env, name: &str) { touch(&e.bin_dirs[0].join(name)); }

    #[test]
    fn nothing_installed() {
        let r = tmp("none"); let e = env(&r);
        let all = detect_all_in(&e);
        assert_eq!(all.len(), 4);
        assert!(all.iter().all(|s| !s.installed && s.method == InstallMethod::None));
    }

    #[test]
    fn steam_native_with_version() {
        let r = tmp("steam"); let e = env(&r);
        bin(&e, "steam");
        touch(&e.home.join(".local/share/Steam/package/steam_client_ubuntu12.manifest"));
        fs::write(e.home.join(".local/share/Steam/package/steam_client_ubuntu12.manifest"), "\"asset\"\n{\n\t\"version\"\t\t\"1700000000\"\n}").unwrap();
        let s = detect_steam(&e);
        assert!(s.installed);
        assert_eq!(s.method, InstallMethod::NativePackage);
        assert_eq!(s.version.as_deref(), Some("build du 2023-11-14"));
    }

    #[test]
    fn steam_manual_and_flatpak() {
        let r = tmp("steam2"); let e = env(&r);
        fs::create_dir_all(e.home.join(".steam/steam")).unwrap();
        assert!(matches!(detect_steam(&e).method, InstallMethod::Manual(_)));
        let r2 = tmp("steam3"); let e2 = env(&r2);
        fs::create_dir_all(e2.home.join(".var/app/com.valvesoftware.Steam")).unwrap();
        let s = detect_steam(&e2);
        assert!(s.installed && s.method == InstallMethod::Flatpak);
    }

    #[test]
    fn battlenet_prefix_exe_and_runner() {
        let r = tmp("bnet"); let e = env(&r);
        let pfx = e.home.join(".local/share/loom/prefixes/battlenet");
        touch(&pfx.join(BNET_EXE));
        fs::create_dir_all(e.home.join(".local/share/Steam/compatibilitytools.d/GE-Proton9-20")).unwrap();
        let s = detect_battlenet(&e);
        assert!(s.installed);
        assert_eq!(s.method, InstallMethod::WinePrefix(pfx));
        assert!(s.notes.iter().any(|n| n.contains("GE-Proton9-20")));
    }

    #[test]
    fn battlenet_hint_lutris_and_prefix_without_exe() {
        let r = tmp("bnet2"); let mut e = env(&r);
        let hint = r.join("custom");
        touch(&hint.join(BNET_EXE));
        e.bnet_prefix_hint = Some(hint.clone());
        assert_eq!(detect_battlenet(&e).method, InstallMethod::WinePrefix(hint));
        let r2 = tmp("bnet3"); let e2 = env(&r2);
        touch(&e2.home.join("Games/battle-net").join(BNET_EXE));
        assert!(detect_battlenet(&e2).installed);
        let r3 = tmp("bnet4"); let e3 = env(&r3);
        fs::create_dir_all(e3.home.join("games/battlenet/drive_c")).unwrap();
        let s = detect_battlenet(&e3);
        assert!(!s.installed && s.notes.iter().any(|n| n.contains("Battle.net.exe")));
        bin(&e3, "wine");
        assert!(detect_battlenet(&e3).notes.iter().any(|n| n.contains("wine système")));
    }

    #[test]
    fn epic_variants() {
        let r = tmp("epic1"); let e = env(&r);
        bin(&e, "legendary"); bin(&e, "heroic");
        let s = detect_epic(&e);
        assert!(s.installed && s.method == InstallMethod::NativePackage);
        assert!(s.notes.iter().any(|n| n.contains("Heroic")));
        let r2 = tmp("epic2"); let e2 = env(&r2);
        fs::create_dir_all(r2.join("flatpak/app/com.heroicgameslauncher.hgl")).unwrap();
        assert_eq!(detect_epic(&e2).method, InstallMethod::Flatpak);
        let r3 = tmp("epic3"); let e3 = env(&r3);
        touch(&e3.home.join("Applications/Heroic-2.15.AppImage"));
        assert_eq!(detect_epic(&e3).method, InstallMethod::AppImage);
    }

    #[test]
    fn gog_variants() {
        let r = tmp("gog1"); let e = env(&r);
        bin(&e, "minigalaxy");
        assert!(detect_gog(&e).installed);
        let r2 = tmp("gog2"); let e2 = env(&r2);
        bin(&e2, "gogdl");
        assert!(detect_gog(&e2).notes.iter().any(|n| n.contains("gogdl")));
        let r3 = tmp("gog3"); let e3 = env(&r3);
        bin(&e3, "heroic");
        assert!(detect_gog(&e3).installed);
        let r4 = tmp("gog4"); let e4 = env(&r4);
        let pfx = e4.home.join("Games/gog-galaxy");
        touch(&pfx.join(GALAXY_EXE));
        assert_eq!(detect_gog(&e4).method, InstallMethod::WinePrefix(pfx));
    }

    fn hints(e: &Env) -> Vec<String> { let s = detect_all_in(e); performance_hints(e, &s) }
    fn has(h: &[String], s: &str) -> bool { h.iter().any(|x| x.contains(s)) }

    #[test]
    fn hints_missing_tools() {
        let r = tmp("h1"); let e = env(&r);
        let h = hints(&e);
        for k in ["gamemoderun", "MangoHud", "Gamescope", "vulkaninfo", "GE-Proton"] { assert!(has(&h, k), "{k}"); }
        for k in ["gamemode", "mangohud", "gamescope", "vulkaninfo"] { bin(&e, if k == "gamemode" { "gamemoderun" } else { k }); }
        fs::create_dir_all(e.home.join(".local/share/Steam/compatibilitytools.d/GE-Proton9-1")).unwrap();
        assert!(hints(&e).is_empty());
    }

    #[test]
    fn hint_steam_flatpak() {
        let r = tmp("h2"); let e = env(&r);
        fs::create_dir_all(e.home.join(".var/app/com.valvesoftware.Steam")).unwrap();
        assert!(has(&hints(&e), "paquet natif"));
        bin(&e, "steam");
        assert!(!has(&hints(&e), "paquet natif"));
    }

    #[test]
    fn hint_epic_heroic_only() {
        let r = tmp("h3"); let e = env(&r);
        bin(&e, "heroic");
        assert!(has(&hints(&e), "legendary"));
        bin(&e, "legendary");
        assert!(!has(&hints(&e), "legendary"));
    }
}
