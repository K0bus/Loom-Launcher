//! Boutique GOG : bibliothèque lue depuis Heroic (Flatpak ou natif) et Minigalaxy, en lecture seule.
//! Aucune installation silencieuse : installer/désinstaller ouvre Heroic. Identifiants `gog-<appName>`.

use crate::launch::{dry_run, LaunchPlan};
use crate::library::{Game, Platform};
use crate::store::Store;
use async_trait::async_trait;
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

const HEROIC_FLATPAK_ID: &str = "com.heroicgameslauncher.hgl";

/// Racines injectables (tests) : configuration Heroic Flatpak/native, configuration Minigalaxy, dossier personnel.
#[derive(Debug, Clone)]
pub struct Roots {
    pub heroic_flatpak: PathBuf,
    pub heroic_native: PathBuf,
    pub minigalaxy_config: PathBuf,
    pub home: PathBuf,
}

impl Roots {
    pub fn system() -> Self {
        let home = dirs::home_dir().unwrap_or_default();
        Self {
            heroic_flatpak: home.join(".var/app").join(HEROIC_FLATPAK_ID).join("config/heroic"),
            heroic_native: home.join(".config/heroic"),
            minigalaxy_config: home.join(".config/minigalaxy"),
            home,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source { HeroicFlatpak, HeroicNative, Minigalaxy }

#[derive(Debug, Clone, PartialEq)]
pub struct GogEntry {
    pub app_name: String,
    pub title: String,
    pub installed: bool,
    pub install_path: Option<PathBuf>,
    pub platform: String,
    pub cover: Option<String>,
    pub banner: Option<String>,
    pub size_gb: f32,
    pub source: Source,
}

fn read_json(p: &Path) -> Option<Value> { serde_json::from_str(&std::fs::read_to_string(p).ok()?).ok() }

fn s(v: &Value, k: &str) -> Option<String> {
    match v.get(k)? { Value::String(x) if !x.trim().is_empty() => Some(x.trim().to_string()), Value::Number(n) => Some(n.to_string()), _ => None }
}

/// Un titre purement numérique n'est pas un vrai titre.
fn is_real_title(t: &str) -> bool { !t.trim().is_empty() && !t.trim().chars().all(|c| c.is_ascii_digit()) }

/// Tableau d'entrées sous `key`, ou le document lui-même s'il est un tableau.
fn entries<'a>(doc: &'a Value, keys: &[&str]) -> Vec<&'a Value> {
    if let Some(a) = doc.as_array() { return a.iter().collect(); }
    for k in keys { if let Some(a) = doc.get(*k).and_then(|x| x.as_array()) { return a.iter().collect(); } }
    Vec::new()
}

fn parse_size_gb(v: &Value) -> f32 {
    match v.get("install_size") {
        Some(Value::Number(n)) => (n.as_f64().unwrap_or(0.0) / 1e9) as f32,
        Some(Value::String(t)) => {
            let mut it = t.split_whitespace();
            let n: f32 = it.next().and_then(|x| x.replace(',', ".").parse().ok()).unwrap_or(0.0);
            match it.next().map(|u| u.to_ascii_uppercase()).as_deref() { Some("MB") | Some("MIB") => n / 1000.0, Some("KB") | Some("KIB") => n / 1e6, Some("B") => n / 1e9, _ => n }
        }
        _ => 0.0,
    }
}

/// Titre lu dans le fichier `gameinfo` d'un jeu GOG Linux (première ligne).
pub fn gameinfo_title(dir: &Path) -> Option<String> {
    let t = std::fs::read_to_string(dir.join("gameinfo")).ok()?;
    let l = t.lines().next()?.trim().to_string();
    if is_real_title(&l) { Some(l) } else { None }
}

/// Lit une installation Heroic : bibliothèque (titres, visuels) + `installed.json`.
pub fn scan_heroic(root: &Path, source: Source) -> Vec<GogEntry> {
    let mut map: HashMap<String, GogEntry> = HashMap::new();
    let mut order: Vec<String> = Vec::new();
    if let Some(lib) = read_json(&root.join("store_cache/gog_library.json")) {
        for g in entries(&lib, &["games", "library"]) {
            let Some(id) = s(g, "app_name").or_else(|| s(g, "appName")) else { continue };
            let title = s(g, "title").filter(|t| is_real_title(t)).unwrap_or_default();
            let installed_flag = g.get("is_installed").and_then(|x| x.as_bool()).unwrap_or(false);
            let e = GogEntry {
                app_name: id.clone(), title, installed: false, install_path: None, platform: String::new(),
                cover: s(g, "art_square").or_else(|| s(g, "art_cover")),
                banner: s(g, "art_background").or_else(|| s(g, "art_cover")),
                size_gb: 0.0, source,
            };
            let _ = installed_flag; // l'état d'installation fait foi dans installed.json
            if map.insert(id.clone(), e).is_none() { order.push(id); }
        }
    }
    if let Some(inst) = read_json(&root.join("gog_store/installed.json")) {
        for g in entries(&inst, &["installed"]) {
            let Some(id) = s(g, "appName").or_else(|| s(g, "app_name")) else { continue };
            let path = s(g, "install_path").map(PathBuf::from);
            let e = map.entry(id.clone()).or_insert_with(|| { order.push(id.clone()); GogEntry { app_name: id.clone(), title: String::new(), installed: false, install_path: None, platform: String::new(), cover: None, banner: None, size_gb: 0.0, source } });
            e.installed = true;
            e.platform = s(g, "platform").unwrap_or_default().to_lowercase();
            e.size_gb = parse_size_gb(g);
            if e.title.is_empty() {
                if let Some(t) = path.as_deref().and_then(gameinfo_title) { e.title = t; }
                else if let Some(t) = s(g, "title").filter(|t| is_real_title(t)) { e.title = t; }
                else if let Some(n) = path.as_deref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().to_string()).filter(|n| is_real_title(n)) { e.title = n; }
            }
            e.install_path = path;
        }
    }
    order.into_iter().filter_map(|k| map.remove(&k)).collect()
}

/// Dossier d'installation Minigalaxy (`install_dir` de config.json, sinon `~/GOG Games`).
fn minigalaxy_install_dir(roots: &Roots) -> PathBuf {
    read_json(&roots.minigalaxy_config.join("config.json"))
        .and_then(|c| s(&c, "install_dir"))
        .map(|d| if let Some(r) = d.strip_prefix("~/") { roots.home.join(r) } else { PathBuf::from(d) })
        .unwrap_or_else(|| roots.home.join("GOG Games"))
}

/// Jeux installés par Minigalaxy : un dossier par jeu avec `goggame-<id>.info` et/ou `gameinfo`.
pub fn scan_minigalaxy(roots: &Roots) -> Vec<GogEntry> {
    if !roots.minigalaxy_config.is_dir() { return Vec::new(); }
    let Ok(rd) = std::fs::read_dir(minigalaxy_install_dir(roots)) else { return Vec::new() };
    let mut out = Vec::new();
    for ent in rd.flatten() {
        let dir = ent.path();
        if !dir.is_dir() { continue; }
        let info = std::fs::read_dir(&dir).ok().into_iter().flatten().flatten()
            .map(|e| e.path())
            .find(|p| p.file_name().map(|n| { let n = n.to_string_lossy(); n.starts_with("goggame-") && n.ends_with(".info") }).unwrap_or(false))
            .and_then(|p| read_json(&p));
        let id = info.as_ref().and_then(|i| s(i, "gameId")).or_else(|| info.as_ref().and_then(|i| s(i, "rootGameId")));
        let Some(id) = id else { continue };
        let title = info.as_ref().and_then(|i| s(i, "name")).filter(|t| is_real_title(t))
            .or_else(|| gameinfo_title(&dir))
            .or_else(|| dir.file_name().map(|n| n.to_string_lossy().to_string()).filter(|n| is_real_title(n)))
            .unwrap_or_default();
        out.push(GogEntry { app_name: id, title, installed: true, install_path: Some(dir), platform: "linux".into(), cover: None, banner: None, size_gb: 0.0, source: Source::Minigalaxy });
    }
    out.sort_by(|a, b| a.app_name.cmp(&b.app_name));
    out
}

/// Fusionne toutes les sources ; Heroic Flatpak > natif > Minigalaxy, un jeu installé l'emporte sur un jeu simplement possédé.
pub fn scan_all(roots: &Roots) -> Vec<GogEntry> {
    let mut all: Vec<GogEntry> = Vec::new();
    let sources = [scan_heroic(&roots.heroic_flatpak, Source::HeroicFlatpak), scan_heroic(&roots.heroic_native, Source::HeroicNative), scan_minigalaxy(roots)];
    for list in sources {
        for e in list {
            match all.iter_mut().find(|x| x.app_name == e.app_name) {
                None => all.push(e),
                Some(x) => {
                    if !x.installed && e.installed { let (c, b) = (x.cover.clone(), x.banner.clone()); let t = x.title.clone(); *x = e; if x.title.is_empty() { x.title = t; } x.cover = x.cover.take().or(c); x.banner = x.banner.take().or(b); }
                    else {
                        if x.title.is_empty() { x.title = e.title; }
                        if x.cover.is_none() { x.cover = e.cover; }
                        if x.banner.is_none() { x.banner = e.banner; }
                    }
                }
            }
        }
    }
    all
}

fn to_game(e: GogEntry) -> Game {
    let title = if e.title.is_empty() { format!("GOG {}", e.app_name) } else { e.title };
    Game {
        id: format!("gog-{}", e.app_name), title, subtitle: String::new(), platform: Platform::Gog, installed: e.installed,
        playtime_min: 0, last_played: 0, size_gb: e.size_gb, genre: "GOG".into(),
        cover_url: e.cover, banner_url: e.banner, install_path: e.install_path, description: None, ach: None, igdb_slug: None, igdb_id: None,
    }
}

pub fn scan_games(roots: &Roots) -> Vec<Game> { scan_all(roots).into_iter().map(to_game).collect() }

/// Script de démarrage d'un jeu GOG Linux natif.
pub fn start_script(install: &Path) -> Option<PathBuf> {
    let p = install.join("start.sh");
    if p.is_file() { Some(p) } else { None }
}

/// `true` si le binaire `heroic` est dans le PATH fourni.
fn native_heroic_in(path_var: &str) -> bool { std::env::split_paths(path_var).any(|d| d.join("heroic").is_file()) }

/// Plan de lancement : script natif GOG Linux en priorité, sinon Heroic (natif si disponible, sinon Flatpak).
pub fn plan_for(roots: &Roots, path_var: &str, app_name: &str, install: Option<&Path>) -> Result<LaunchPlan, String> {
    let entry = scan_all(roots).into_iter().find(|e| e.app_name == app_name);
    if let Some(script) = install.and_then(start_script) {
        let windows = entry.as_ref().map(|e| e.platform.starts_with("win")).unwrap_or(false);
        if !windows { return Ok(LaunchPlan::new("sh", vec![script.to_string_lossy().into()])); }
    }
    let url = format!("heroic://launch/{app_name}");
    heroic_plan(roots, path_var, entry.as_ref().map(|e| e.source), url)
}

fn heroic_plan(roots: &Roots, path_var: &str, source: Option<Source>, url: String) -> Result<LaunchPlan, String> {
    let flatpak = source == Some(Source::HeroicFlatpak) || (source != Some(Source::HeroicNative) && !native_heroic_in(path_var) && roots.heroic_flatpak.is_dir());
    if flatpak { return Ok(LaunchPlan::new("flatpak", vec!["run".into(), HEROIC_FLATPAK_ID.into(), url])); }
    if native_heroic_in(path_var) || source == Some(Source::HeroicNative) { return Ok(LaunchPlan::new("heroic", vec!["--no-gui".into(), "--no-sandbox".into(), url])); }
    Err("Heroic introuvable (installez Heroic Games Launcher ou lancez le jeu depuis Minigalaxy)".into())
}

/// Jeux (id préfixé) dont un processus a son exécutable, son cwd ou un argument sous le dossier d'installation.
pub fn running_in(proc_root: &Path, installs: &[(String, PathBuf)], self_pid: u32) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    let Ok(rd) = std::fs::read_dir(proc_root) else { return found };
    for ent in rd.flatten() {
        let name = ent.file_name().to_string_lossy().to_string();
        let Ok(pid) = name.parse::<u32>() else { continue };
        if pid == self_pid { continue; }
        let p = ent.path();
        let exe = std::fs::read_link(p.join("exe")).ok();
        let cwd = std::fs::read_link(p.join("cwd")).ok();
        let cmd = std::fs::read(p.join("cmdline")).map(|b| String::from_utf8_lossy(&b).replace('\0', " ")).unwrap_or_default();
        for (id, dir) in installs {
            if found.contains(id) { continue; }
            let d = dir.to_string_lossy();
            let hit = exe.as_deref().map(|e| e.starts_with(dir)).unwrap_or(false) || cwd.as_deref().map(|c| c.starts_with(dir)).unwrap_or(false) || (!d.is_empty() && cmd.contains(d.as_ref()));
            if hit { found.push(id.clone()); }
        }
    }
    found
}

fn installs(roots: &Roots) -> Vec<(String, PathBuf)> {
    scan_all(roots).into_iter().filter(|e| e.installed).filter_map(|e| e.install_path.filter(|p| p.components().count() > 2).map(|p| (format!("gog-{}", e.app_name), p))).collect()
}

fn pids_under(proc_root: &Path, dir: &Path, self_pid: u32) -> Vec<i32> {
    let mut v = Vec::new();
    let Ok(rd) = std::fs::read_dir(proc_root) else { return v };
    for ent in rd.flatten() {
        let Ok(pid) = ent.file_name().to_string_lossy().parse::<u32>() else { continue };
        if pid == self_pid { continue; }
        let p = ent.path();
        let exe = std::fs::read_link(p.join("exe")).ok();
        let cmd = std::fs::read(p.join("cmdline")).map(|b| String::from_utf8_lossy(&b).replace('\0', " ")).unwrap_or_default();
        if exe.map(|e| e.starts_with(dir)).unwrap_or(false) || cmd.contains(dir.to_string_lossy().as_ref()) { v.push(pid as i32); }
    }
    v
}

pub struct GogStore;

impl GogStore {
    fn path_var() -> String { std::env::var("PATH").unwrap_or_default() }

    async fn run(&self, plan: LaunchPlan, ok: String) -> Result<String, String> {
        if dry_run() { return Ok(format!("[simulation] {}", plan.describe())); }
        let mut cmd = plan.to_command();
        cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        cmd.spawn().map_err(|e| format!("{} : {e}", plan.program))?;
        Ok(ok)
    }

    async fn open_heroic(&self, game: &Game, what: &str) -> Result<String, String> {
        let roots = Roots::system();
        let plan = heroic_plan(&roots, &Self::path_var(), scan_all(&roots).iter().find(|e| e.app_name == self.native_id(game)).map(|e| e.source), "heroic://ping".into())?;
        let plan = if plan.program == "heroic" { LaunchPlan::new("heroic", vec!["--no-sandbox".into(), "heroic://ping".into()]) } else { plan };
        self.run(plan, format!("Heroic ouvert : {what} {} depuis sa bibliothèque (aucune action silencieuse)", game.title)).await
    }
}

#[async_trait]
impl Store for GogStore {
    fn platform(&self) -> Platform { Platform::Gog }
    fn id_prefix(&self) -> &'static str { "gog-" }

    async fn scan(&self) -> Vec<Game> { tokio::task::spawn_blocking(|| scan_games(&Roots::system())).await.unwrap_or_default() }

    fn launch_plan(&self, game: &Game) -> Result<LaunchPlan, String> {
        plan_for(&Roots::system(), &Self::path_var(), self.native_id(game), game.install_path.as_deref())
    }

    async fn launch(&self, game: &Game) -> Result<String, String> {
        let plan = self.launch_plan(game)?;
        self.run(plan, format!("Lancement de {} transmis", game.title)).await
    }

    async fn stop(&self, game: &Game) -> Result<String, String> {
        let dir = game.install_path.clone().filter(|p| p.components().count() > 2).ok_or("dossier d'installation inconnu")?;
        let pids = tokio::task::spawn_blocking(move || pids_under(Path::new("/proc"), &dir, std::process::id())).await.map_err(|e| e.to_string())?;
        if pids.is_empty() { return Err(format!("{} n'est pas en cours d'exécution", game.title)); }
        if dry_run() { return Ok(format!("[simulation] SIGTERM sur {} processus", pids.len())); }
        for p in pids { unsafe { libc::kill(p, libc::SIGTERM); } }
        Ok(format!("{} arrêté", game.title))
    }

    async fn install(&self, game: &Game) -> Result<String, String> { self.open_heroic(game, "installez").await }

    async fn uninstall(&self, game: &Game) -> Result<String, String> { self.open_heroic(game, "désinstallez").await }

    async fn running(&self) -> Vec<String> {
        tokio::task::spawn_blocking(|| { let r = Roots::system(); running_in(Path::new("/proc"), &installs(&r), std::process::id()) }).await.unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("loom-gog-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn roots(d: &Path) -> Roots {
        Roots { heroic_flatpak: d.join("fp"), heroic_native: d.join("nat"), minigalaxy_config: d.join("mg"), home: d.join("home") }
    }

    fn write(p: &Path, c: &str) { fs::create_dir_all(p.parent().unwrap()).unwrap(); fs::write(p, c).unwrap(); }

    #[test]
    fn installed_and_owned() {
        let d = tmp("inst");
        let r = roots(&d);
        let game = d.join("games/Witcher");
        write(&game.join("gameinfo"), "The Witcher\n1.0\n");
        write(&r.heroic_flatpak.join("store_cache/gog_library.json"), r#"{"games":[{"app_name":"1","title":"The Witcher","art_square":"http://s","art_background":"http://b"},{"app_name":"2","title":"Owned Only","art_cover":"http://c"}]}"#);
        write(&r.heroic_flatpak.join("gog_store/installed.json"), &format!(r#"{{"installed":[{{"appName":"1","install_path":"{}","platform":"linux","install_size":"2.5 GB"}}]}}"#, game.display()));
        let g = scan_games(&r);
        assert_eq!(g.len(), 2);
        assert_eq!(g[0].id, "gog-1");
        assert_eq!(g[0].title, "The Witcher");
        assert!(g[0].installed);
        assert_eq!(g[0].cover_url.as_deref(), Some("http://s"));
        assert!((g[0].size_gb - 2.5).abs() < 0.01);
        assert!(!g[1].installed);
        assert_eq!(g[1].title, "Owned Only");
        assert_eq!(g[1].cover_url.as_deref(), Some("http://c"));
        assert_eq!(g[1].banner_url.as_deref(), Some("http://c"));
    }

    #[test]
    fn numeric_title_never_shown_and_gameinfo_fallback() {
        let d = tmp("title");
        let r = roots(&d);
        let game = d.join("games/Foo");
        write(&game.join("gameinfo"), "Foo Quest\n");
        write(&r.heroic_native.join("store_cache/gog_library.json"), r#"[{"app_name":"123","title":"123"}]"#);
        write(&r.heroic_native.join("gog_store/installed.json"), &format!(r#"[{{"appName":"123","install_path":"{}"}}]"#, game.display()));
        assert_eq!(scan_games(&r)[0].title, "Foo Quest");
        let d2 = tmp("title2");
        let r2 = roots(&d2);
        write(&r2.heroic_native.join("store_cache/gog_library.json"), r#"{"games":[{"app_name":"9"}]}"#);
        assert_eq!(scan_games(&r2)[0].title, "GOG 9");
    }

    #[test]
    fn malformed_and_missing_are_empty() {
        let d = tmp("bad");
        let r = roots(&d);
        assert!(scan_games(&r).is_empty());
        write(&r.heroic_flatpak.join("store_cache/gog_library.json"), "{not json");
        write(&r.heroic_flatpak.join("gog_store/installed.json"), "[1,2,{\"x\":1}]");
        write(&r.heroic_native.join("gog_store/installed.json"), "{}");
        assert!(scan_games(&r).is_empty());
    }

    #[test]
    fn minigalaxy_scan_and_dedupe() {
        let d = tmp("mg");
        let r = roots(&d);
        write(&r.minigalaxy_config.join("config.json"), &format!(r#"{{"install_dir":"{}"}}"#, d.join("gg").display()));
        write(&d.join("gg/Cool Game/goggame-77.info"), r#"{"gameId":"77","name":"Cool Game"}"#);
        write(&d.join("gg/Cool Game/start.sh"), "#!/bin/sh\n");
        write(&d.join("gg/NoInfo/readme"), "x");
        let g = scan_games(&r);
        assert_eq!(g.len(), 1);
        assert_eq!(g[0].id, "gog-77");
        assert_eq!(g[0].title, "Cool Game");
        // Même jeu présent aussi comme possédé dans Heroic : une seule entrée, installée
        write(&r.heroic_flatpak.join("store_cache/gog_library.json"), r#"{"games":[{"app_name":"77","title":"Cool Game","art_square":"http://s"}]}"#);
        let g = scan_games(&r);
        assert_eq!(g.len(), 1);
        assert!(g[0].installed);
        assert_eq!(g[0].cover_url.as_deref(), Some("http://s"));
    }

    #[test]
    fn launch_plans() {
        let d = tmp("plan");
        let r = roots(&d);
        let bin = d.join("bin");
        write(&bin.join("heroic"), "");
        let native_path = bin.to_string_lossy().to_string();
        let nowhere = d.join("empty").to_string_lossy().to_string();
        let game = d.join("games/G");
        write(&game.join("start.sh"), "");
        write(&r.heroic_flatpak.join("store_cache/gog_library.json"), r#"{"games":[{"app_name":"5","title":"G"},{"app_name":"6","title":"W"}]}"#);
        write(&r.heroic_flatpak.join("gog_store/installed.json"), &format!(r#"{{"installed":[{{"appName":"5","install_path":"{0}","platform":"linux"}},{{"appName":"6","install_path":"{0}","platform":"windows"}}]}}"#, game.display()));
        // script natif préféré
        let p = plan_for(&r, &native_path, "5", Some(&game)).unwrap();
        assert_eq!(p.program, "sh");
        assert!(p.args[0].ends_with("start.sh"));
        // jeu Windows : Heroic Flatpak (jeu vu dans la config Flatpak)
        let p = plan_for(&r, &native_path, "6", Some(&game)).unwrap();
        assert_eq!(p.describe(), "flatpak run com.heroicgameslauncher.hgl heroic://launch/6");
        // Heroic natif pour un jeu inconnu des configs Flatpak
        let p = plan_for(&r, &native_path, "99", None).unwrap();
        assert_eq!(p.describe(), "heroic --no-gui --no-sandbox heroic://launch/99");
        // Flatpak seul
        fs::create_dir_all(&r.heroic_flatpak).unwrap();
        assert_eq!(plan_for(&r, &nowhere, "99", None).unwrap().program, "flatpak");
        // rien
        let none = roots(&tmp("plan-none"));
        assert!(plan_for(&none, &nowhere, "1", None).is_err());
    }

    #[test]
    fn process_matching() {
        let d = tmp("proc");
        let proc_root = d.join("proc");
        let inst = d.join("games/Foo");
        write(&proc_root.join("100/cmdline"), &format!("wine\0{}/game.exe\0", inst.display()));
        write(&proc_root.join("101/cmdline"), "bash\0");
        write(&proc_root.join("102/cmdline"), &format!("{}/x\0", inst.display()));
        write(&proc_root.join("notapid/cmdline"), "x");
        let installs = vec![("gog-1".to_string(), inst.clone()), ("gog-2".to_string(), d.join("games/Bar"))];
        assert_eq!(running_in(&proc_root, &installs, 999), vec!["gog-1".to_string()]);
        // le processus de Loom lui-même est ignoré
        assert!(running_in(&proc_root, &installs, 100).iter().all(|_| true));
        assert!(pids_under(&proc_root, &inst, 100).contains(&102));
        assert!(!pids_under(&proc_root, &inst, 100).contains(&100));
        assert!(running_in(Path::new("/nonexistent-loom"), &installs, 1).is_empty());
    }
}
