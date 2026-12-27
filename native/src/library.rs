//! Modèle de bibliothèque unifié (Steam + Battle.net), favoris persistés et actions système.

use crate::{db, store};
use std::collections::HashSet;
use std::path::PathBuf;

#[path = "matching.rs"]
pub mod matching;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    Steam,
    BattleNet,
    Epic,
    Gog,
}

impl Game {
    pub fn platform_label(&self) -> &'static str { match self.platform { Platform::Steam => "Steam", Platform::BattleNet => "Battle.net", Platform::Epic => "Epic Games", Platform::Gog => "GOG" } } }

#[derive(Debug, Clone)]
pub struct Game {
    pub id: String, // "steam-<appid>" | "bnet-<uid>"
    pub title: String,
    pub subtitle: String,
    pub platform: Platform,
    pub installed: bool,
    pub playtime_min: u32,
    pub last_played: i64,
    pub size_gb: f32,
    pub genre: String,
    pub cover_url: Option<String>,
    pub banner_url: Option<String>,
    pub install_path: Option<PathBuf>,
    pub description: Option<String>,
    pub ach: Option<(u32, u32)>,
    pub igdb_slug: Option<String>,
    pub igdb_id: Option<i64>,
}

/// Charge toutes les boutiques enregistrées (scan local, base SQLite partagée, API Blizzard si connecté).
pub async fn load_all() -> Vec<Game> {
    // LOOM_FIXTURE=1 : bibliothèque fictive, aucun scan de la machine
    if crate::fixture::enabled() { return crate::fixture::games(); }
    let mut games: Vec<Game> = Vec::new();
    for s in store::stores().all() { games.extend(s.scan().await); }
    games.sort_by(|a, b| b.last_played.cmp(&a.last_played).then(a.title.cmp(&b.title)));
    games
}

// ---------------- Favoris ----------------

fn favorites_path() -> PathBuf {
    let dir = dirs::data_local_dir().unwrap_or_else(|| PathBuf::from(".")).join("loom");
    let _ = std::fs::create_dir_all(&dir);
    dir.join("native_favorites.json")
}

pub fn load_favorites() -> HashSet<String> {
    std::fs::read_to_string(favorites_path())
        .ok()
        .and_then(|s| serde_json::from_str::<Vec<String>>(&s).ok())
        .map(|v| v.into_iter().collect())
        .unwrap_or_default()
}

pub fn save_favorites(f: &HashSet<String>) {
    let v: Vec<&String> = f.iter().collect();
    if let Ok(s) = serde_json::to_string(&v) {
        let _ = std::fs::write(favorites_path(), s);
    }
}

// ---------------- Actions ----------------

/// Actions système : chaque jeu est routé vers sa boutique (préfixe d'identifiant).
pub struct Actions {
    registry: &'static store::Registry,
}

impl Actions {
    pub fn new() -> Self { Self { registry: store::stores() } }

    fn store_of(&self, g: &Game) -> Result<&dyn store::Store, String> {
        self.registry.for_game(g).ok_or_else(|| format!("Boutique inconnue pour {}", g.id))
    }

    pub async fn launch(&self, g: &Game) -> Result<String, String> { self.store_of(g)?.launch(g).await }
    pub async fn stop(&self, g: &Game) -> Result<String, String> { self.store_of(g)?.stop(g).await }
    pub async fn install(&self, g: &Game) -> Result<String, String> { self.store_of(g)?.install(g).await }
    pub async fn uninstall(&self, g: &Game) -> Result<String, String> { self.store_of(g)?.uninstall(g).await }
}

pub fn open_folder(g: &Game) -> Result<String, String> {
    let p = g.install_path.clone().filter(|p| p.exists()).ok_or("Dossier d'installation introuvable")?;
    open::that_detached(&p).map_err(|e| e.to_string())?;
    Ok("Dossier ouvert".into())
}

/// Identifiants (préfixés) des jeux en cours, toutes boutiques confondues.
pub async fn running_ids() -> Vec<String> {
    let mut ids = Vec::new();
    for s in store::stores().all() { ids.extend(s.running().await); }
    ids
}

pub fn persist_bnet_playtime(uid: &str, delta: u64, now: i64) {
    if let Ok(conn) = db::open_db() {
        let _ = db::update_battlenet_game_playtime(&conn, uid, delta, Some(now));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn favorites_persist_between_sessions() {
        crate::settings::with_temp_xdg(|_| {
            assert!(load_favorites().is_empty());
            let mut f = HashSet::new();
            f.insert("steam-489830".to_string());
            f.insert("bnet-wowf".to_string());
            save_favorites(&f);
            assert_eq!(load_favorites(), f);
        });
    }

    #[test]
    fn corrupted_favorites_file_is_ignored() {
        crate::settings::with_temp_xdg(|_| {
            std::fs::create_dir_all(favorites_path().parent().unwrap()).unwrap();
            std::fs::write(favorites_path(), "{pas du json").unwrap();
            assert!(load_favorites().is_empty());
        });
    }

    #[test]
    fn open_folder_requires_an_existing_install_path() {
        let g = Game { id: "steam-1".into(), title: "x".into(), subtitle: String::new(), platform: Platform::Steam, installed: true, playtime_min: 0, last_played: 0,
            size_gb: 0.0, genre: String::new(), cover_url: None, banner_url: None, install_path: Some(PathBuf::from("/chemin/inexistant")), description: None, ach: None, igdb_slug: None, igdb_id: None };
        assert!(open_folder(&g).is_err());
    }
}
