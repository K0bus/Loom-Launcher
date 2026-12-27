//! Abstraction des boutiques : un trait `Store` implémenté par Steam et Battle.net.
//! Ajouter une boutique (Epic, GOG…) = implémenter `Store` et l'ajouter à `stores()`.

use crate::launch::LaunchPlan;
use crate::library::{Game, Platform};
use crate::{battlenet, steam};
use async_trait::async_trait;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::OnceLock;

/// Une boutique de jeux : scan de la bibliothèque, plan de lancement, détection des jeux en cours
/// et actions système. Les identifiants de jeux sont `<id_prefix><id natif>` (ex. `steam-730`).
#[async_trait]
pub trait Store: Send + Sync {
    fn platform(&self) -> Platform;
    /// Préfixe des identifiants de cette boutique, tiret compris (`"steam-"`).
    fn id_prefix(&self) -> &'static str;
    async fn scan(&self) -> Vec<Game>;
    /// Commande de lancement prévue (rien n'est exécuté).
    fn launch_plan(&self, game: &Game) -> Result<LaunchPlan, String>;
    async fn launch(&self, game: &Game) -> Result<String, String>;
    async fn stop(&self, game: &Game) -> Result<String, String>;
    async fn install(&self, game: &Game) -> Result<String, String>;
    async fn uninstall(&self, game: &Game) -> Result<String, String>;
    /// Identifiants préfixés des jeux en cours.
    async fn running(&self) -> Vec<String>;

    /// Identifiant natif (sans préfixe).
    fn native_id<'a>(&self, game: &'a Game) -> &'a str { game.id.strip_prefix(self.id_prefix()).unwrap_or(&game.id) }
}

/// Liste ordonnée des boutiques ; le routage se fait par préfixe d'identifiant.
pub struct Registry {
    stores: Vec<Box<dyn Store>>,
}

impl Registry {
    pub fn new(stores: Vec<Box<dyn Store>>) -> Self { Self { stores } }
    pub fn all(&self) -> impl Iterator<Item = &dyn Store> { self.stores.iter().map(|s| s.as_ref()) }
    pub fn for_id(&self, id: &str) -> Option<&dyn Store> { self.all().find(|s| id.starts_with(s.id_prefix())) }
    pub fn for_game(&self, game: &Game) -> Option<&dyn Store> { self.for_id(&game.id).or_else(|| self.all().find(|s| s.platform() == game.platform)) }
}

/// Boutiques de l'application (Steam puis Battle.net).
pub fn stores() -> &'static Registry {
    static REG: OnceLock<Registry> = OnceLock::new();
    REG.get_or_init(|| Registry::new(vec![Box::new(SteamStore), Box::new(BattleNetStore::new()), Box::new(crate::epic::EpicStore::new()), Box::new(crate::gog::GogStore)]))
}

// ---------------- Steam ----------------

pub struct SteamStore;

#[async_trait]
impl Store for SteamStore {
    fn platform(&self) -> Platform { Platform::Steam }
    fn id_prefix(&self) -> &'static str { "steam-" }

    async fn scan(&self) -> Vec<Game> {
        let steam_task = tokio::task::spawn_blocking(steam::scan_library);
        let summaries = tokio::task::spawn_blocking(steam::achievement_summaries).await.unwrap_or_default();
        let mut games: Vec<Game> = Vec::new();
        if let Ok(list) = steam_task.await {
            for g in list {
                // Nom : manifest local pour les jeux installés, sinon cache boutique ; non-jeux écartés
                if crate::steam_names::lookup(&g.appid).and_then(|e| e.kind).map(|k| crate::steam_names::is_non_game(&k)).unwrap_or(false) { continue; }
                // Jeu non installé que la boutique ne connaît plus (retiré/supprimé) : pas de « Steam App N » affiché
                if !g.installed && crate::steam_names::is_placeholder(&g.name) && crate::steam_names::lookup(&g.appid).map(|e| e.name.is_none()).unwrap_or(false) { continue; }
                // Repli par nom quand le type Steam est inconnu ; un jeu déjà joué n'est jamais masqué.
                if g.playtime_minutes == 0 && !g.installed && crate::library::matching::looks_like_non_game(&g.name) { continue; }
                let title = if crate::steam_names::is_placeholder(&g.name) { crate::steam_names::resolved_name(&g.appid, &g.name) } else { crate::steam_names::clean_title(&g.name) };
                games.push(Game {
                    id: format!("steam-{}", g.appid),
                    title,
                    subtitle: String::new(),
                    platform: Platform::Steam,
                    installed: g.installed,
                    playtime_min: g.playtime_minutes,
                    last_played: g.last_played,
                    size_gb: g.size_gb,
                    genre: "Steam".into(),
                    cover_url: Some(steam::cover_url(&g.appid)),
                    banner_url: Some(steam::banner_url(&g.appid)),
                    install_path: g.install_path,
                    description: None,
                    ach: summaries.get(&g.appid).cloned(),
                    igdb_slug: None,
                    igdb_id: None,
                });
            }
        }
        // Images et infos viennent d'IGDB (cache disque) quand une fiche est associée à l'AppID
        for g in games.iter_mut() {
            if let Some(ig) = g.id.strip_prefix("steam-").and_then(crate::igdb::cached_steam) {
                if let Some(c) = ig.cover_url() { g.cover_url = Some(c); }
                if let Some(b) = ig.banner_url() { g.banner_url = Some(b); }
                if let Some(first) = ig.genres.first() { g.genre = first.clone(); }
            }
        }
        games
    }

    fn launch_plan(&self, game: &Game) -> Result<LaunchPlan, String> { Ok(steam::plan("rungameid", self.native_id(game))) }

    async fn launch(&self, game: &Game) -> Result<String, String> {
        steam::launch(self.native_id(game))?;
        Ok(format!("Lancement de {} transmis à Steam", game.title))
    }

    async fn stop(&self, game: &Game) -> Result<String, String> {
        tokio::task::spawn_blocking(steam::stop).await.map_err(|e| e.to_string())?;
        Ok(format!("{} arrêté", game.title))
    }

    async fn install(&self, game: &Game) -> Result<String, String> {
        steam::install(self.native_id(game))?;
        Ok(format!("Assistant d'installation Steam ouvert pour {}", game.title))
    }

    async fn uninstall(&self, game: &Game) -> Result<String, String> {
        steam::uninstall(self.native_id(game))?;
        Ok(format!("Désinstallation de {} demandée à Steam", game.title))
    }

    async fn running(&self) -> Vec<String> {
        match tokio::task::spawn_blocking(steam::running_app).await {
            Ok((Some(aid), _)) => vec![format!("steam-{aid}")],
            _ => Vec::new(),
        }
    }
}

// ---------------- Battle.net ----------------

pub struct BattleNetStore {
    state: battlenet::launcher::BattleNetLauncherState,
}

impl BattleNetStore {
    pub fn new() -> Self { Self { state: battlenet::launcher::BattleNetLauncherState::new() } }
}

#[async_trait]
impl Store for BattleNetStore {
    fn platform(&self) -> Platform { Platform::BattleNet }
    fn id_prefix(&self) -> &'static str { "bnet-" }

    async fn scan(&self) -> Vec<Game> { scan_battlenet().await }

    fn launch_plan(&self, game: &Game) -> Result<LaunchPlan, String> {
        let cfg = crate::db::open_db().ok().and_then(|c| crate::db::get_battlenet_config(&c).ok()).ok_or("configuration Battle.net absente")?;
        battlenet::launcher::plan_battlenet_launch(&cfg, self.native_id(game))
    }

    async fn launch(&self, game: &Game) -> Result<String, String> {
        battlenet::launcher::launch_battlenet_game(&self.state, self.native_id(game)).await?;
        Ok(format!("Lancement de {} via Battle.net", game.title))
    }

    async fn stop(&self, game: &Game) -> Result<String, String> {
        battlenet::launcher::kill_battlenet_game(&self.state, self.native_id(game)).await?;
        Ok(format!("{} arrêté", game.title))
    }

    // Comme le front Vue : l'installation passe par le client Battle.net
    async fn install(&self, game: &Game) -> Result<String, String> {
        battlenet::launcher::launch_battlenet_game(&self.state, self.native_id(game)).await?;
        Ok(format!("Ouverture de Battle.net pour {}", game.title))
    }

    async fn uninstall(&self, game: &Game) -> Result<String, String> {
        battlenet::launcher::kill_battlenet_game(&self.state, self.native_id(game)).await?;
        Ok("Désinstallation Battle.net : à effectuer depuis le client Battle.net".into())
    }

    async fn running(&self) -> Vec<String> {
        battlenet::launcher::scan_running_battlenet_processes().into_keys().map(|uid| format!("bnet-{}", uid.to_lowercase())).collect()
    }
}

#[derive(serde::Deserialize)]
struct Art {
    cover: Option<String>,
    banner: Option<String>,
    genre: Option<Vec<String>>,
    desc: Option<String>,
    igdb_id: Option<i64>,
    igdb_slug: Option<String>,
}

fn blizzard_art() -> HashMap<String, Art> {
    serde_json::from_str(include_str!("blizzard_art.json")).unwrap_or_default()
}

async fn scan_battlenet() -> Vec<Game> {
    let art = blizzard_art();
    let mut out: Vec<Game> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    let local = tokio::task::spawn_blocking(|| -> Result<Vec<crate::db::BattleNetGameRecord>, String> {
        let conn = crate::db::open_db().map_err(|e| e.to_string())?;
        let cfg = crate::db::get_battlenet_config(&conn).map_err(|e| e.to_string())?;
        crate::battlenet::detector::scan_prefix_and_external_games(&PathBuf::from(&cfg.wine_prefix_path), &conn)
    })
    .await;

    let make = |uid: &str, name: String, version: Option<String>, cover: Option<String>, banner: Option<String>| {
        let a = art.get(&uid.to_lowercase());
        let subtitle = version.map(|v| format!("Build {v}")).unwrap_or_else(|| "Plateforme Battle.net".into());
        (
            a.and_then(|a| a.cover.clone()).or(cover),
            a.and_then(|a| a.banner.clone()).or(banner),
            a.and_then(|a| a.genre.as_ref()).and_then(|g| g.first().cloned()).unwrap_or_else(|| "Battle.net".into()),
            subtitle,
            name,
        )
    };

    if let Ok(Ok(list)) = local {
        for g in list {
            let uid = g.product_uid.to_lowercase();
            seen.insert(uid.clone());
            let (cover, banner, genre, subtitle, name) = make(&uid, g.name.clone(), g.version_build.clone(), None, None);
            out.push(Game {
                id: format!("bnet-{uid}"),
                title: name,
                subtitle,
                platform: Platform::BattleNet,
                installed: g.is_installed,
                playtime_min: (g.playtime_seconds / 60) as u32,
                last_played: g.last_played.unwrap_or(0),
                size_gb: 0.0,
                genre,
                cover_url: cover,
                banner_url: banner,
                install_path: Some(PathBuf::from(g.install_path)),
                description: art.get(&uid).and_then(|a| a.desc.clone()),
                ach: None,
                igdb_slug: art.get(&uid).and_then(|a| a.igdb_slug.clone()),
                igdb_id: art.get(&uid).and_then(|a| a.igdb_id),
            });
        }
    }

    // Jeux possédés dans le compte Blizzard (uniquement si un compte est connecté)
    if let Ok(Some(_)) = crate::battlenet::auth::ensure_valid_blizzard_account().await {
        if let Ok(owned) = crate::battlenet::auth::get_blizzard_owned_games().await {
            for og in owned {
                let uid = og.product_uid.to_lowercase();
                if !seen.insert(uid.clone()) { continue; }
                let (cover, banner, genre, subtitle, name) =
                    make(&uid, og.name.clone(), og.version_build.clone(), og.cover_url.clone(), og.banner_url.clone());
                out.push(Game {
                    id: format!("bnet-{uid}"),
                    title: name,
                    subtitle,
                    platform: Platform::BattleNet,
                    installed: og.is_installed,
                    playtime_min: 0,
                    last_played: 0,
                    size_gb: 0.0,
                    genre,
                    cover_url: cover,
                    banner_url: banner,
                    install_path: og.install_path.map(PathBuf::from),
                    description: art.get(&uid).and_then(|a| a.desc.clone()).or(og.summary.clone()),
                    ach: None,
                    igdb_slug: art.get(&uid).and_then(|a| a.igdb_slug.clone()),
                    igdb_id: art.get(&uid).and_then(|a| a.igdb_id),
                });
            }
        }
    }
    // Jaquette / bannière issues d'IGDB (cache disque) quand elles sont connues
    for g in out.iter_mut() {
        if let Some(ig) = g.igdb_slug.as_deref().and_then(crate::igdb::cached).or(g.igdb_id.and_then(|i| crate::igdb::cached(&i.to_string()))) {
            if let Some(c) = ig.cover_url() { g.cover_url = Some(c); }
            if let Some(b) = ig.banner_url() { g.banner_url = Some(b); }
            if !ig.genres.is_empty() { g.genre = ig.genres[0].clone(); }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game(id: &str, platform: Platform) -> Game {
        Game { id: id.into(), title: "T".into(), subtitle: String::new(), platform, installed: true, playtime_min: 0, last_played: 0, size_gb: 0.0, genre: String::new(),
            cover_url: None, banner_url: None, install_path: None, description: None, ach: None, igdb_slug: None, igdb_id: None }
    }

    /// Boutique factice en mémoire : prouve que le registre route sans connaître Steam ni Battle.net.
    struct FakeStore;

    #[async_trait]
    impl Store for FakeStore {
        fn platform(&self) -> Platform { Platform::Steam }
        fn id_prefix(&self) -> &'static str { "fake-" }
        async fn scan(&self) -> Vec<Game> { vec![game("fake-1", Platform::Steam)] }
        fn launch_plan(&self, g: &Game) -> Result<LaunchPlan, String> { Ok(LaunchPlan::new("fake", vec![self.native_id(g).to_string()])) }
        async fn launch(&self, g: &Game) -> Result<String, String> { Ok(format!("launch {}", self.native_id(g))) }
        async fn stop(&self, _: &Game) -> Result<String, String> { Err("stop".into()) }
        async fn install(&self, _: &Game) -> Result<String, String> { Ok("install".into()) }
        async fn uninstall(&self, _: &Game) -> Result<String, String> { Ok("uninstall".into()) }
        async fn running(&self) -> Vec<String> { vec!["fake-1".into()] }
    }

    #[test]
    fn registry_routes_by_id_prefix() {
        let reg = Registry::new(vec![Box::new(FakeStore), Box::new(SteamStore), Box::new(BattleNetStore::new())]);
        assert_eq!(reg.for_id("fake-9").unwrap().id_prefix(), "fake-");
        assert_eq!(reg.for_id("steam-730").unwrap().platform(), Platform::Steam);
        assert_eq!(reg.for_id("bnet-wowf").unwrap().platform(), Platform::BattleNet);
        assert!(reg.for_id("gog-1").is_none());
    }

    #[test]
    fn default_registry_has_steam_then_battlenet() {
        let p: Vec<Platform> = stores().all().map(|s| s.platform()).collect();
        assert_eq!(p, vec![Platform::Steam, Platform::BattleNet, Platform::Epic, Platform::Gog]);
    }

    #[tokio::test]
    async fn registry_dispatches_to_fake_store() {
        let reg = Registry::new(vec![Box::new(FakeStore)]);
        let g = game("fake-42", Platform::Steam);
        let s = reg.for_game(&g).unwrap();
        assert_eq!(s.launch(&g).await.unwrap(), "launch 42");
        assert_eq!(s.install(&g).await.unwrap(), "install");
        assert!(s.stop(&g).await.is_err());
        assert_eq!(s.launch_plan(&g).unwrap().describe(), "fake 42");
        assert_eq!(reg.all().next().unwrap().scan().await.len(), 1);
        assert_eq!(reg.all().next().unwrap().running().await, vec!["fake-1".to_string()]);
    }

    #[test]
    fn steam_launch_plan_targets_rungameid() {
        let p = SteamStore.launch_plan(&game("steam-730", Platform::Steam)).unwrap();
        assert_eq!(p.args, vec!["steam://rungameid/730".to_string()]);
    }

    #[test]
    fn blizzard_art_table_is_valid_and_has_igdb_references() {
        let art = blizzard_art();
        assert!(art.len() >= 10);
        let wowf = art.get("wowf").expect("WoW Forever présent");
        assert_eq!(wowf.igdb_slug.as_deref(), Some("world-of-warcraft-forever"));
        assert!(wowf.cover.as_deref().unwrap_or("").starts_with("https://"));
    }

}
