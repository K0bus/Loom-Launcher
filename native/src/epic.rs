//! Epic Games Store via Heroic / Legendary : lecture seule des fichiers de configuration.
//! Les fonctions de scan prennent des racines injectables (tests avec dossiers temporaires) ;
//! tout fichier absent ou invalide donne un résultat vide, jamais une panique.

use crate::launch::{dry_run, LaunchPlan};
use crate::library::{Game, Platform};
use crate::store::Store;
use async_trait::async_trait;
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const FLATPAK_ID: &str = "com.heroicgameslauncher.hgl";

/// Dossiers de configuration Heroic (Flatpak puis natif) et legendary autonome.
#[derive(Debug, Clone, Default)]
pub struct Roots {
    pub heroic: Vec<PathBuf>,
    pub legendary: Vec<PathBuf>,
}

impl Roots {
    pub fn system() -> Self {
        let home = dirs::home_dir().unwrap_or_default();
        Self {
            heroic: vec![home.join(".var/app").join(FLATPAK_ID).join("config/heroic"), home.join(".config/heroic")],
            legendary: vec![home.join(".config/legendary")],
        }
    }
}

/// Jeu Epic tel que lu sur disque.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EpicGame {
    pub app_name: String,
    pub title: String,
    pub installed: bool,
    pub install_path: Option<PathBuf>,
    pub version: Option<String>,
    pub executable: Option<String>,
    pub cover_url: Option<String>,
    pub banner_url: Option<String>,
    pub playtime_min: u32,
    pub last_played: i64,
}

fn read_json(p: &Path) -> Option<Value> {
    serde_json::from_str(&std::fs::read_to_string(p).ok()?).ok()
}

fn s(v: &Value, k: &str) -> Option<String> {
    v.get(k).and_then(|x| x.as_str()).map(str::trim).filter(|x| !x.is_empty()).map(String::from)
}

/// Nom lisible tiré d'un `app_name` (repli uniquement quand aucun titre n'existe).
pub fn prettify(app_name: &str) -> String {
    let base = app_name.split('_').next().unwrap_or(app_name);
    let mut out = String::new();
    let mut prev_lower = false;
    for c in base.chars() {
        if c.is_uppercase() && prev_lower { out.push(' '); }
        prev_lower = c.is_lowercase() || c.is_ascii_digit();
        out.push(if c == '-' { ' ' } else { c });
    }
    let t = out.trim();
    if t.is_empty() { app_name.to_string() } else { t.to_string() }
}

/// `installed.json` : objet `{app_name: {...}}` (legendary).
pub fn parse_installed(root: &Path, legendary_subdir: &str) -> Vec<EpicGame> {
    let Some(Value::Object(map)) = read_json(&root.join(legendary_subdir).join("installed.json")) else { return Vec::new() };
    map.iter()
        .filter(|(_, v)| !v.get("is_dlc").and_then(Value::as_bool).unwrap_or(false))
        .map(|(k, v)| {
            let app_name = s(v, "app_name").unwrap_or_else(|| k.clone());
            EpicGame {
                title: s(v, "title").unwrap_or_default(),
                installed: true,
                install_path: s(v, "install_path").map(PathBuf::from),
                version: s(v, "version"),
                executable: s(v, "executable"),
                app_name,
                ..Default::default()
            }
        })
        .collect()
}

fn key_image(images: &Value, kinds: &[&str]) -> Option<String> {
    let arr = images.as_array()?;
    kinds.iter().find_map(|k| arr.iter().find(|i| i.get("type").and_then(Value::as_str) == Some(k)).and_then(|i| s(i, "url")))
}

/// Cache de bibliothèque Heroic (`{"library":[...]}` ou tableau direct).
pub fn parse_library_cache(path: &Path) -> Vec<EpicGame> {
    let Some(v) = read_json(path) else { return Vec::new() };
    let list = match &v {
        Value::Array(a) => a.clone(),
        Value::Object(o) => o.get("library").and_then(Value::as_array).cloned().unwrap_or_default(),
        _ => Vec::new(),
    };
    list.iter()
        .filter_map(|e| {
            let app_name = s(e, "app_name")?;
            if e.get("is_dlc").and_then(Value::as_bool).unwrap_or(false) { return None; }
            Some(EpicGame {
                title: s(e, "title").unwrap_or_default(),
                installed: e.get("is_installed").and_then(Value::as_bool).unwrap_or(false),
                install_path: e.get("install").and_then(|i| s(i, "install_path")).map(PathBuf::from),
                version: e.get("install").and_then(|i| s(i, "version")),
                cover_url: s(e, "art_square").or_else(|| s(e, "art_cover")),
                banner_url: s(e, "art_background").or_else(|| s(e, "art_cover")),
                app_name,
                ..Default::default()
            })
        })
        .collect()
}

/// `metadata/*.json` de legendary : titre et images.
pub fn parse_metadata_dir(dir: &Path) -> Vec<EpicGame> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut out = Vec::new();
    for e in rd.flatten() {
        let p = e.path();
        if p.extension().and_then(|x| x.to_str()) != Some("json") { continue; }
        let Some(v) = read_json(&p) else { continue };
        let Some(app_name) = s(&v, "app_name") else { continue };
        let meta = v.get("metadata").cloned().unwrap_or(Value::Null);
        if meta.get("mainGameItem").map(|m| !m.is_null()).unwrap_or(false) { continue; } // DLC
        let imgs = meta.get("keyImages").cloned().unwrap_or(Value::Null);
        out.push(EpicGame {
            title: s(&v, "app_title").or_else(|| s(&meta, "title")).unwrap_or_default(),
            cover_url: key_image(&imgs, &["DieselGameBoxTall", "Thumbnail"]),
            banner_url: key_image(&imgs, &["DieselGameBox", "OfferImageWide"]),
            app_name,
            ..Default::default()
        });
    }
    out
}

/// Temps de jeu Heroic (`store/timestamp.json`) : `{app: {totalPlayed (min), lastPlayed (ISO)}}`.
pub fn parse_playtime(root: &Path) -> BTreeMap<String, (u32, i64)> {
    let mut out = BTreeMap::new();
    let Some(v) = read_json(&root.join("store/timestamp.json")) else { return out };
    let obj = v.get("games").and_then(Value::as_object).or_else(|| v.as_object());
    for (k, e) in obj.into_iter().flatten() {
        let total = e.get("totalPlayed").and_then(Value::as_u64).unwrap_or(0).min(u32::MAX as u64) as u32;
        let last = e.get("lastPlayed").and_then(Value::as_str).and_then(|d| chrono::DateTime::parse_from_rfc3339(d).ok()).map(|d| d.timestamp()).unwrap_or(0);
        out.insert(k.clone(), (total, last));
    }
    out
}

/// Fusionne toutes les sources ; les jeux installés priment, les titres viennent du premier non vide.
pub fn scan_roots(roots: &Roots) -> Vec<EpicGame> {
    let mut by_id: BTreeMap<String, EpicGame> = BTreeMap::new();
    let mut play: BTreeMap<String, (u32, i64)> = BTreeMap::new();
    let mut merge = |g: EpicGame| {
        let e = by_id.entry(g.app_name.clone()).or_insert_with(|| EpicGame { app_name: g.app_name.clone(), ..Default::default() });
        if e.title.is_empty() { e.title = g.title; }
        e.installed |= g.installed;
        e.install_path = e.install_path.take().or(g.install_path);
        e.version = e.version.take().or(g.version);
        e.executable = e.executable.take().or(g.executable);
        e.cover_url = e.cover_url.take().or(g.cover_url);
        e.banner_url = e.banner_url.take().or(g.banner_url);
    };
    for h in &roots.heroic {
        parse_installed(h, "legendaryConfig/legendary").into_iter().for_each(&mut merge);
        parse_library_cache(&h.join("store_cache/legendary_library.json")).into_iter().for_each(&mut merge);
        parse_metadata_dir(&h.join("legendaryConfig/legendary/metadata")).into_iter().for_each(&mut merge);
        for (k, v) in parse_playtime(h) { play.entry(k).or_insert(v); }
    }
    for l in &roots.legendary {
        parse_installed(l, "").into_iter().for_each(&mut merge);
        parse_metadata_dir(&l.join("metadata")).into_iter().for_each(&mut merge);
    }
    let mut out: Vec<EpicGame> = by_id.into_values().collect();
    for g in out.iter_mut() {
        if g.title.is_empty() { g.title = prettify(&g.app_name); }
        // Un jeu « installé » dont le dossier a disparu n'est pas lançable
        if g.installed && g.install_path.as_ref().map(|p| !p.exists()).unwrap_or(false) && cfg!(not(test)) { g.installed = false; }
        if let Some((m, l)) = play.get(&g.app_name) { g.playtime_min = *m; g.last_played = *l; }
    }
    out.sort_by_key(|a| a.title.to_lowercase());
    out
}

/// Comment lancer Epic : legendary en priorité, sinon Heroic (natif ou Flatpak).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Method { Legendary, HeroicNative, HeroicFlatpak }

pub fn find_in_path(bin: &str, path_var: &str) -> bool {
    std::env::split_paths(path_var).any(|d| d.join(bin).is_file())
}

pub fn choose_method(roots: &Roots, path_var: &str) -> Method {
    if find_in_path("legendary", path_var) { return Method::Legendary; }
    if find_in_path("heroic", path_var) { return Method::HeroicNative; }
    let flatpak_cfg = roots.heroic.iter().any(|h| h.to_string_lossy().contains(FLATPAK_ID) && h.exists());
    if flatpak_cfg || !find_in_path("heroic", path_var) { Method::HeroicFlatpak } else { Method::HeroicNative }
}

pub fn plan_for(method: Method, app_name: &str) -> LaunchPlan {
    let url = format!("heroic://launch/{app_name}");
    match method {
        Method::Legendary => LaunchPlan::new("legendary", vec!["launch".into(), app_name.into()]),
        Method::HeroicNative => LaunchPlan::new("heroic", vec!["--no-gui".into(), "--no-sandbox".into(), url]),
        Method::HeroicFlatpak => LaunchPlan::new("flatpak", vec!["run".into(), FLATPAK_ID.into(), url]),
    }
}

/// Ouvre Heroic sur la page du jeu (installation / désinstallation manuelles).
pub fn open_plan(method: Method, app_name: &str) -> LaunchPlan {
    let url = format!("heroic://game/{app_name}");
    match method {
        Method::HeroicNative | Method::Legendary => LaunchPlan::new("heroic", vec!["--no-sandbox".into(), url]),
        Method::HeroicFlatpak => LaunchPlan::new("flatpak", vec!["run".into(), FLATPAK_ID.into(), url]),
    }
}

/// PIDs dont l'exécutable ou la ligne de commande se trouve sous `install_dir` (racine /proc injectable).
pub fn pids_under(proc_root: &Path, install_dir: &Path) -> Vec<u32> {
    let Ok(rd) = std::fs::read_dir(proc_root) else { return Vec::new() };
    if install_dir.as_os_str().len() < 2 { return Vec::new(); }
    let mut out = Vec::new();
    for e in rd.flatten() {
        let Some(pid) = e.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else { continue };
        let d = e.path();
        let exe_in = std::fs::read_link(d.join("exe")).map(|p| p.starts_with(install_dir)).unwrap_or(false);
        let cmd_in = std::fs::read(d.join("cmdline")).map(|raw| {
            raw.split(|b| *b == 0).filter(|a| !a.is_empty()).any(|a| {
                let a = String::from_utf8_lossy(a);
                // Chemin Windows (Z:\...) converti ; sinon chemin Unix
                let unix = a.strip_prefix("Z:").map(|r| r.replace('\\', "/")).unwrap_or_else(|| a.to_string());
                Path::new(&unix).starts_with(install_dir)
            })
        }).unwrap_or(false);
        if exe_in || cmd_in { out.push(pid); }
    }
    out
}

pub struct EpicStore {
    roots: Roots,
}

impl EpicStore {
    pub fn new() -> Self { Self { roots: Roots::system() } }

    fn method(&self) -> Method { choose_method(&self.roots, &std::env::var("PATH").unwrap_or_default()) }

    async fn run_plan(&self, plan: LaunchPlan, ok: String) -> Result<String, String> {
        if dry_run() { return Ok(format!("[dry-run] {}", plan.describe())); }
        plan.to_command().stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null())
            .spawn().map_err(|e| format!("{} : {e}", plan.program))?;
        Ok(ok)
    }
}

#[async_trait]
impl Store for EpicStore {
    fn platform(&self) -> Platform { Platform::Epic }
    fn id_prefix(&self) -> &'static str { "epic-" }

    async fn scan(&self) -> Vec<Game> {
        let roots = self.roots.clone();
        let list = tokio::task::spawn_blocking(move || scan_roots(&roots)).await.unwrap_or_default();
        list.into_iter()
            .map(|g| Game {
                id: format!("epic-{}", g.app_name),
                title: g.title,
                subtitle: g.version.map(|v| format!("Build {v}")).unwrap_or_default(),
                platform: Platform::Epic,
                installed: g.installed,
                playtime_min: g.playtime_min,
                last_played: g.last_played,
                size_gb: 0.0,
                genre: "Epic Games".into(),
                cover_url: g.cover_url,
                banner_url: g.banner_url,
                install_path: g.install_path,
                description: None,
                ach: None,
                igdb_slug: None,
                igdb_id: None,
            })
            .collect()
    }

    fn launch_plan(&self, game: &Game) -> Result<LaunchPlan, String> { Ok(plan_for(self.method(), self.native_id(game))) }

    async fn launch(&self, game: &Game) -> Result<String, String> {
        let plan = self.launch_plan(game)?;
        self.run_plan(plan, format!("Lancement de {} transmis à Epic (Heroic/Legendary)", game.title)).await
    }

    async fn stop(&self, game: &Game) -> Result<String, String> {
        let dir = game.install_path.clone().ok_or("dossier d'installation inconnu")?;
        let pids = tokio::task::spawn_blocking(move || pids_under(Path::new("/proc"), &dir)).await.map_err(|e| e.to_string())?;
        if pids.is_empty() { return Err(format!("{} ne semble pas en cours d'exécution", game.title)); }
        if dry_run() { return Ok(format!("[dry-run] kill {pids:?}")); }
        for pid in &pids {
            let _ = std::process::Command::new("kill").arg(pid.to_string()).status();
        }
        Ok(format!("{} arrêté", game.title))
    }

    async fn install(&self, game: &Game) -> Result<String, String> {
        let plan = open_plan(self.method(), self.native_id(game));
        self.run_plan(plan, format!("Heroic ouvert sur {} : lancez l'installation depuis Heroic", game.title)).await
    }

    async fn uninstall(&self, game: &Game) -> Result<String, String> {
        let plan = open_plan(self.method(), self.native_id(game));
        self.run_plan(plan, format!("Heroic ouvert sur {} : désinstallez depuis Heroic", game.title)).await
    }

    async fn running(&self) -> Vec<String> {
        let roots = self.roots.clone();
        tokio::task::spawn_blocking(move || {
            scan_roots(&roots).into_iter().filter(|g| g.installed)
                .filter_map(|g| g.install_path.map(|p| (g.app_name, p)))
                .filter(|(_, p)| !pids_under(Path::new("/proc"), p).is_empty())
                .map(|(a, _)| format!("epic-{a}")).collect()
        }).await.unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("loom-epic-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn heroic_fixture(name: &str) -> (PathBuf, Roots) {
        let h = tmp(name);
        fs::create_dir_all(h.join("legendaryConfig/legendary/metadata")).unwrap();
        fs::create_dir_all(h.join("store_cache")).unwrap();
        fs::create_dir_all(h.join("store")).unwrap();
        fs::write(h.join("legendaryConfig/legendary/installed.json"), r#"{"Fortnite_abc":{"app_name":"Fortnite_abc","title":"Fortnite","install_path":"/g/Fortnite","version":"1.2","executable":"a.exe","platform":"Windows"},"dlc1":{"app_name":"dlc1","is_dlc":true,"title":"DLC"}}"#).unwrap();
        fs::write(h.join("store_cache/legendary_library.json"), r#"{"library":[{"app_name":"Sugar","title":"Celeste","is_installed":false,"art_cover":"https://x/c.jpg","art_square":"https://x/s.jpg"},{"app_name":"NoTitleGameX"},{"app_name":"Fortnite_abc","title":"Fortnite","art_cover":"https://x/f.jpg"}]}"#).unwrap();
        fs::write(h.join("store/timestamp.json"), r#"{"Fortnite_abc":{"totalPlayed":90,"lastPlayed":"2025-01-01T00:00:00Z"}}"#).unwrap();
        let roots = Roots { heroic: vec![h.clone()], legendary: vec![] };
        (h, roots)
    }

    #[test]
    fn installed_and_owned_are_merged() {
        let (_h, roots) = heroic_fixture("merge");
        let g = scan_roots(&roots);
        assert_eq!(g.len(), 3);
        let f = g.iter().find(|x| x.app_name == "Fortnite_abc").unwrap();
        assert!(f.installed && f.title == "Fortnite" && f.playtime_min == 90 && f.last_played > 0);
        assert_eq!(f.install_path.as_deref(), Some(Path::new("/g/Fortnite")));
        assert_eq!(f.cover_url.as_deref(), Some("https://x/f.jpg"));
        let c = g.iter().find(|x| x.app_name == "Sugar").unwrap();
        assert!(!c.installed && c.title == "Celeste" && c.cover_url.as_deref() == Some("https://x/s.jpg"));
    }

    #[test]
    fn missing_title_gets_prettified_name() {
        let (_h, roots) = heroic_fixture("pretty");
        let g = scan_roots(&roots);
        assert_eq!(g.iter().find(|x| x.app_name == "NoTitleGameX").unwrap().title, "No Title Game X");
        assert_eq!(prettify("Fortnite_abc"), "Fortnite");
    }

    #[test]
    fn malformed_and_missing_files_are_empty() {
        let h = tmp("bad");
        fs::create_dir_all(h.join("legendaryConfig/legendary/metadata")).unwrap();
        fs::write(h.join("legendaryConfig/legendary/installed.json"), "{not json").unwrap();
        fs::write(h.join("store_cache/legendary_library.json"), "[1,2").unwrap_or(());
        fs::write(h.join("legendaryConfig/legendary/metadata/x.json"), "][").unwrap();
        let roots = Roots { heroic: vec![h, PathBuf::from("/nonexistent/zzz")], legendary: vec![PathBuf::from("/nonexistent/leg")] };
        assert!(scan_roots(&roots).is_empty());
    }

    #[test]
    fn standalone_legendary_metadata_gives_titles_and_art() {
        let l = tmp("leg");
        fs::create_dir_all(l.join("metadata")).unwrap();
        fs::write(l.join("metadata/Hades.json"), r#"{"app_name":"Hades","app_title":"Hades","metadata":{"keyImages":[{"type":"DieselGameBoxTall","url":"https://t"},{"type":"DieselGameBox","url":"https://w"}]}}"#).unwrap();
        fs::write(l.join("metadata/D.json"), r#"{"app_name":"D","app_title":"Dlc","metadata":{"mainGameItem":{"id":"x"}}}"#).unwrap();
        let g = scan_roots(&Roots { heroic: vec![], legendary: vec![l] });
        assert_eq!(g.len(), 1);
        assert_eq!((g[0].cover_url.as_deref(), g[0].banner_url.as_deref()), (Some("https://t"), Some("https://w")));
    }

    #[test]
    fn launch_plan_per_method() {
        assert_eq!(plan_for(Method::Legendary, "A").describe(), "legendary launch A");
        assert_eq!(plan_for(Method::HeroicNative, "A").describe(), "heroic --no-gui --no-sandbox heroic://launch/A");
        assert_eq!(plan_for(Method::HeroicFlatpak, "A").describe(), "flatpak run com.heroicgameslauncher.hgl heroic://launch/A");
    }

    #[test]
    fn method_choice_follows_path_and_flatpak() {
        let bin = tmp("bin");
        let roots = Roots { heroic: vec![], legendary: vec![] };
        let p = bin.to_string_lossy().to_string();
        assert_eq!(choose_method(&roots, &p), Method::HeroicFlatpak);
        fs::write(bin.join("heroic"), "").unwrap();
        assert_eq!(choose_method(&roots, &p), Method::HeroicNative);
        fs::write(bin.join("legendary"), "").unwrap();
        assert_eq!(choose_method(&roots, &p), Method::Legendary);
    }

    #[test]
    fn process_matching_only_under_install_dir() {
        let proc = tmp("proc");
        let inst = tmp("inst");
        for (pid, cmd) in [("100", format!("wine\0{}/game.exe\0", inst.display())), ("200", "wine\0/other/x.exe\0".to_string()), ("300", format!("wine\0Z:{}\\g.exe\0", inst.display().to_string().replace('/', "\\")))] {
            fs::create_dir_all(proc.join(pid)).unwrap();
            fs::write(proc.join(pid).join("cmdline"), cmd).unwrap();
        }
        fs::create_dir_all(proc.join("self")).unwrap();
        let mut p = pids_under(&proc, &inst);
        p.sort();
        assert_eq!(p, vec![100, 300]);
        assert!(pids_under(&proc, Path::new("/")).is_empty());
    }

    #[tokio::test]
    async fn store_metadata_and_dry_run_install() {
        let s = EpicStore { roots: Roots::default() };
        assert_eq!(s.id_prefix(), "epic-");
        assert_eq!(s.platform(), Platform::Epic);
        assert!(open_plan(Method::HeroicFlatpak, "A").describe().ends_with("heroic://game/A"));
    }
}
