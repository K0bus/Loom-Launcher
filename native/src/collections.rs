//! Collections, tags, jeux masqués et mode de tri de la bibliothèque (issue #13).
//!
//! Tout l'état vit dans `Collections` (pur, testable) et est persisté en JSON dans
//! `~/.local/share/loom/native_collections.json`. Les identifiants de jeux qui n'existent plus
//! (jeu désinstallé, boutique absente) sont conservés mais ignorés à l'affichage.

use crate::library::Game;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

const MAX_NAME: usize = 40;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SortMode {
    #[default]
    LastPlayed,
    Name,
    Playtime,
    Platform,
}

impl SortMode {
    pub fn next(self) -> Self {
        match self {
            Self::LastPlayed => Self::Name,
            Self::Name => Self::Playtime,
            Self::Playtime => Self::Platform,
            Self::Platform => Self::LastPlayed,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::LastPlayed => "Tri : dernière partie",
            Self::Name => "Tri : nom",
            Self::Playtime => "Tri : temps de jeu",
            Self::Platform => "Tri : plateforme",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Collection {
    pub id: String,
    pub name: String,
    /// Identifiants de jeux, dans l'ordre choisi par l'utilisateur.
    #[serde(default)]
    pub games: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Collections {
    #[serde(default)]
    pub collections: Vec<Collection>,
    #[serde(default)]
    pub tags: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    pub hidden: BTreeSet<String>,
    #[serde(default)]
    pub sort: SortMode,
}

fn clean(s: &str) -> String { s.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(MAX_NAME).collect() }

impl Collections {
    // ---------------- collections ----------------

    /// Crée une collection et renvoie son id ; si le nom existe déjà (insensible à la casse),
    /// renvoie l'id existant. `None` si le nom est vide.
    pub fn create_collection(&mut self, name: &str) -> Option<String> {
        let name = clean(name);
        if name.is_empty() { return None; }
        if let Some(c) = self.collections.iter().find(|c| c.name.to_lowercase() == name.to_lowercase()) { return Some(c.id.clone()); }
        let mut n = self.collections.len() + 1;
        let id = loop {
            let id = format!("col-{n}");
            if !self.collections.iter().any(|c| c.id == id) { break id; }
            n += 1;
        };
        self.collections.push(Collection { id: id.clone(), name, games: Vec::new() });
        Some(id)
    }

    pub fn rename_collection(&mut self, id: &str, name: &str) -> bool {
        let name = clean(name);
        if name.is_empty() || self.collections.iter().any(|c| c.id != id && c.name.to_lowercase() == name.to_lowercase()) { return false; }
        match self.collections.iter_mut().find(|c| c.id == id) { Some(c) => { c.name = name; true } None => false }
    }

    pub fn delete_collection(&mut self, id: &str) -> bool {
        let before = self.collections.len();
        self.collections.retain(|c| c.id != id);
        self.collections.len() != before
    }

    pub fn add_to_collection(&mut self, id: &str, game: &str) -> bool {
        match self.collections.iter_mut().find(|c| c.id == id) {
            Some(c) if !c.games.iter().any(|g| g == game) => { c.games.push(game.to_string()); true }
            _ => false,
        }
    }

    pub fn remove_from_collection(&mut self, id: &str, game: &str) -> bool {
        match self.collections.iter_mut().find(|c| c.id == id) {
            Some(c) => { let n = c.games.len(); c.games.retain(|g| g != game); c.games.len() != n }
            None => false,
        }
    }

    pub fn in_collection(&self, id: &str, game: &str) -> bool {
        self.collections.iter().any(|c| c.id == id && c.games.iter().any(|g| g == game))
    }

    /// Ajoute le jeu à la collection s'il n'y est pas, l'en retire sinon.
    pub fn toggle_in_collection(&mut self, id: &str, game: &str) -> bool {
        if self.in_collection(id, game) { self.remove_from_collection(id, game) } else { self.add_to_collection(id, game) }
    }

    // ---------------- tags ----------------

    pub fn add_tag(&mut self, game: &str, tag: &str) -> bool {
        let tag = clean(tag);
        if tag.is_empty() { return false; }
        let list = self.tags.entry(game.to_string()).or_default();
        if list.iter().any(|t| t.to_lowercase() == tag.to_lowercase()) { return false; }
        list.push(tag);
        true
    }

    pub fn remove_tag(&mut self, game: &str, tag: &str) -> bool {
        let Some(list) = self.tags.get_mut(game) else { return false };
        let n = list.len();
        list.retain(|t| t != tag);
        let removed = list.len() != n;
        if list.is_empty() { self.tags.remove(game); }
        removed
    }

    pub fn tags_of(&self, game: &str) -> &[String] { self.tags.get(game).map(Vec::as_slice).unwrap_or(&[]) }

    // ---------------- masquage ----------------

    pub fn is_hidden(&self, game: &str) -> bool { self.hidden.contains(game) }

    /// Bascule le masquage et renvoie le nouvel état (`true` = masqué).
    pub fn toggle_hidden(&mut self, game: &str) -> bool {
        if !self.hidden.remove(game) { self.hidden.insert(game.to_string()); true } else { false }
    }

    // ---------------- persistance ----------------

    fn path() -> PathBuf {
        let dir = dirs::data_local_dir().unwrap_or_else(|| PathBuf::from(".")).join("loom");
        let _ = std::fs::create_dir_all(&dir);
        dir.join("native_collections.json")
    }

    /// Fichier absent ou corrompu : état vide.
    pub fn load() -> Self {
        std::fs::read_to_string(Self::path()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
    }

    pub fn save(&self) {
        if let Ok(s) = serde_json::to_string_pretty(self) { let _ = std::fs::write(Self::path(), s); }
    }
}

/// Trie les jeux selon le mode choisi (ordre stable, titre en second critère).
pub fn sort_games(games: &mut [&Game], mode: SortMode) {
    match mode {
        SortMode::LastPlayed => games.sort_by(|a, b| b.last_played.cmp(&a.last_played).then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))),
        SortMode::Name => games.sort_by_key(|g| g.title.to_lowercase()),
        SortMode::Playtime => games.sort_by(|a, b| b.playtime_min.cmp(&a.playtime_min).then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))),
        SortMode::Platform => games.sort_by(|a, b| a.platform_label().cmp(b.platform_label()).then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::Platform;

    fn game(id: &str, title: &str, platform: Platform, playtime: u32, last: i64) -> Game {
        Game { id: id.into(), title: title.into(), subtitle: String::new(), platform, installed: true, playtime_min: playtime, last_played: last, size_gb: 0.0,
            genre: String::new(), cover_url: None, banner_url: None, install_path: None, description: None, ach: None, igdb_slug: None, igdb_id: None }
    }

    #[test]
    fn collections_create_rename_delete() {
        let mut c = Collections::default();
        assert_eq!(c.create_collection("   "), None);
        let id = c.create_collection("  RPG   solo ").unwrap();
        assert_eq!(c.collections[0].name, "RPG solo");
        assert_eq!(c.create_collection("rpg SOLO"), Some(id.clone()), "même nom = même collection");
        let other = c.create_collection("Coop").unwrap();
        assert_ne!(id, other);
        assert!(!c.rename_collection(&id, "coop"), "nom déjà pris");
        assert!(!c.rename_collection(&id, ""));
        assert!(c.rename_collection(&id, "RPG"));
        assert!(!c.rename_collection("nope", "x"));
        assert!(c.delete_collection(&id));
        assert!(!c.delete_collection(&id));
        let again = c.create_collection("Neuf").unwrap();
        assert_ne!(again, other, "les ids restent uniques après suppression");
    }

    #[test]
    fn collection_membership_keeps_order_and_rejects_duplicates() {
        let mut c = Collections::default();
        let id = c.create_collection("Favoris du soir").unwrap();
        assert!(c.add_to_collection(&id, "steam-2"));
        assert!(c.add_to_collection(&id, "gog-1"));
        assert!(!c.add_to_collection(&id, "steam-2"));
        assert!(!c.add_to_collection("inconnue", "steam-2"));
        assert_eq!(c.collections[0].games, vec!["steam-2", "gog-1"]);
        assert!(c.toggle_in_collection(&id, "steam-2"));
        assert!(!c.in_collection(&id, "steam-2"));
        assert!(c.toggle_in_collection(&id, "steam-2"));
        assert_eq!(c.collections[0].games, vec!["gog-1", "steam-2"]);
        assert!(!c.remove_from_collection(&id, "absent"));
    }

    #[test]
    fn tags_are_trimmed_deduplicated_and_removable() {
        let mut c = Collections::default();
        assert!(c.add_tag("steam-1", "  Coop "));
        assert!(!c.add_tag("steam-1", "coop"));
        assert!(!c.add_tag("steam-1", "  "));
        assert!(c.add_tag("steam-1", "à finir"));
        assert_eq!(c.tags_of("steam-1"), ["Coop", "à finir"]);
        assert!(c.tags_of("steam-2").is_empty());
        assert!(c.remove_tag("steam-1", "Coop"));
        assert!(!c.remove_tag("steam-1", "Coop"));
        assert!(c.remove_tag("steam-1", "à finir"));
        assert!(c.tags.is_empty(), "plus d'entrée vide");
    }

    #[test]
    fn hide_and_unhide() {
        let mut c = Collections::default();
        assert!(!c.is_hidden("steam-1"));
        assert!(c.toggle_hidden("steam-1"));
        assert!(c.is_hidden("steam-1"));
        assert!(!c.toggle_hidden("steam-1"));
        assert!(!c.is_hidden("steam-1"));
    }

    #[test]
    fn sort_modes() {
        let a = game("steam-1", "Zelda", Platform::Steam, 10, 300);
        let b = game("gog-1", "alpha", Platform::Gog, 500, 100);
        let d = game("bnet-1", "Mario", Platform::BattleNet, 0, 0);
        let ids = |m| { let mut v = vec![&a, &b, &d]; sort_games(&mut v, m); v.iter().map(|g| g.id.clone()).collect::<Vec<_>>() };
        assert_eq!(ids(SortMode::LastPlayed), ["steam-1", "gog-1", "bnet-1"]);
        assert_eq!(ids(SortMode::Name), ["gog-1", "bnet-1", "steam-1"]);
        assert_eq!(ids(SortMode::Playtime), ["gog-1", "steam-1", "bnet-1"]);
        assert_eq!(ids(SortMode::Platform), ["bnet-1", "gog-1", "steam-1"]);
        let mut m = SortMode::LastPlayed;
        for _ in 0..4 { m = m.next(); }
        assert_eq!(m, SortMode::LastPlayed);
    }

    #[test]
    fn persistence_roundtrip() {
        crate::settings::with_temp_xdg(|_| {
            assert_eq!(Collections::load(), Collections::default());
            let mut c = Collections::default();
            let id = c.create_collection("RPG").unwrap();
            c.add_to_collection(&id, "steam-1");
            c.add_tag("steam-1", "coop");
            c.toggle_hidden("gog-9");
            c.sort = SortMode::Playtime;
            c.save();
            assert_eq!(Collections::load(), c);
        });
    }

    #[test]
    fn corrupted_or_partial_file_is_tolerated() {
        crate::settings::with_temp_xdg(|_| {
            std::fs::write(Collections::path(), "{pas du json").unwrap();
            assert_eq!(Collections::load(), Collections::default());
            std::fs::write(Collections::path(), r#"{"hidden":["steam-1"]}"#).unwrap();
            let c = Collections::load();
            assert!(c.is_hidden("steam-1") && c.collections.is_empty() && c.sort == SortMode::LastPlayed);
            std::fs::write(Collections::path(), r#"{"sort":"inconnu"}"#).unwrap();
            assert_eq!(Collections::load(), Collections::default());
        });
    }

    #[test]
    fn unknown_game_ids_are_harmless() {
        let mut c = Collections::default();
        let id = c.create_collection("Vieux").unwrap();
        c.add_to_collection(&id, "steam-disparu");
        c.toggle_hidden("steam-disparu");
        c.add_tag("steam-disparu", "x");
        let g = game("steam-1", "A", Platform::Steam, 0, 0);
        assert!(!c.in_collection(&id, &g.id) && !c.is_hidden(&g.id) && c.tags_of(&g.id).is_empty());
        let mut v = vec![&g];
        sort_games(&mut v, SortMode::Name);
        assert_eq!(v.len(), 1);
    }
}
