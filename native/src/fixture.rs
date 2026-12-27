//! Mode « fixture » (`LOOM_FIXTURE=1`) : bibliothèque fictive et déterministe pour les captures d'écran de la CI.
//!
//! Actif uniquement si la variable vaut exactement `1`. Dans ce mode :
//! - `library::load_all` renvoie `games()` au lieu de scanner la machine ;
//! - favoris et collections viennent de `favorites()` / `collections()` (jamais lus sur disque) ;
//! - `HOME` et les dossiers XDG sont redirigés vers un dossier temporaire (`sandbox`) : rien n'est
//!   lu ni écrit dans les vraies données (`~/.local/share/loom`, `~/.config`…) ;
//! - tout le réseau est coupé (client HTTP sans route, pas de vérification de mise à jour, ni IGDB,
//!   ni résolution des noms Steam, ni compte Blizzard/Microsoft, ni enregistrement nxm://).

use crate::collections::Collections;
use crate::library::{Game, Platform};
use std::collections::HashSet;
use std::path::PathBuf;

/// Date de référence fixe (déterministe) : 2025-10-01 00:00:00 UTC.
const BASE: i64 = 1_759_276_800;
const DAY: i64 = 86_400;

fn is_enabled(v: Option<&str>) -> bool { v == Some("1") }

/// Vrai uniquement si `LOOM_FIXTURE` vaut exactement `1`.
pub fn enabled() -> bool { is_enabled(std::env::var("LOOM_FIXTURE").ok().as_deref()) }

/// Redirige HOME et les dossiers XDG vers un dossier temporaire. À appeler avant tout accès disque
/// et avant de démarrer des threads.
pub fn sandbox() -> PathBuf {
    let root = std::env::temp_dir().join(format!("loom-fixture-{}", std::process::id()));
    for (k, sub) in [("HOME", "home"), ("XDG_DATA_HOME", "data"), ("XDG_CONFIG_HOME", "config"), ("XDG_CACHE_HOME", "cache"), ("XDG_STATE_HOME", "state")] {
        let p = root.join(sub);
        let _ = std::fs::create_dir_all(&p);
        std::env::set_var(k, &p);
    }
    root
}

/// (id natif, titre, installé, minutes jouées, jours depuis BASE de la dernière partie (0 = jamais), taille Go, genre)
type Row = (&'static str, &'static str, bool, u32, i64, f32, &'static str);

const STEAM: [Row; 9] = [
    ("1091500", "Cyberpunk 2077", true, 5230, 3, 68.4, "RPG"),
    ("1245620", "ELDEN RING", true, 8120, 1, 49.9, "Action RPG"),
    ("292030", "The Witcher 3: Wild Hunt - Game of the Year Edition", true, 12480, 12, 50.0, "RPG"),
    ("620", "Portal 2", true, 840, 160, 11.0, "Puzzle"),
    ("1145360", "Hades", true, 3150, 21, 15.2, "Roguelike"),
    ("413150", "Stardew Valley", false, 2760, 90, 0.0, "Simulation"),
    ("367520", "Hollow Knight", false, 1190, 240, 0.0, "Metroidvania"),
    ("1086940", "Baldur's Gate 3", true, 9900, 0, 122.0, "RPG"),
    ("730", "CS2", false, 0, 0, 0.0, "FPS"),
];

const BNET: [Row; 5] = [
    ("wow", "World of Warcraft", true, 41200, 2, 98.5, "MMORPG"),
    ("d4", "Diablo IV", true, 2310, 30, 90.0, "Action RPG"),
    ("ow", "Overwatch 2", false, 760, 200, 0.0, "FPS"),
    ("hs", "Hearthstone", true, 5400, 8, 3.5, "Card game"),
    ("s2", "StarCraft II", false, 0, 0, 0.0, "RTS"),
];

const EPIC: [Row; 5] = [
    ("fortnite", "Fortnite", true, 1980, 5, 32.0, "Battle royale"),
    ("rocketleague", "Rocket League", true, 4620, 14, 20.0, "Sport"),
    ("alanwake2", "Alan Wake 2", false, 0, 0, 0.0, "Horreur"),
    ("controlultimate", "Control Ultimate Edition", true, 1240, 45, 42.0, "Action"),
    ("gtav", "Grand Theft Auto V Enhanced", false, 300, 365, 0.0, "Action"),
];

const GOG: [Row; 5] = [
    ("witcher2", "The Witcher 2: Assassins of Kings Enhanced Edition", false, 2100, 400, 0.0, "RPG"),
    ("discoelysium", "Disco Elysium - The Final Cut", true, 3300, 60, 25.0, "RPG"),
    ("gwent", "GWENT", true, 640, 120, 4.0, "Card game"),
    ("fallout2", "Fallout 2", true, 1500, 700, 0.6, "RPG"),
    ("ftl", "FTL", false, 0, 0, 0.0, "Stratégie"),
];

fn build(platform: Platform, prefix: &str, rows: &[Row]) -> Vec<Game> {
    rows.iter().map(|&(native, title, installed, playtime_min, days, size_gb, genre)| Game {
        id: format!("{prefix}{native}"),
        title: title.into(),
        subtitle: String::new(),
        platform,
        installed,
        playtime_min,
        last_played: if days == 0 { 0 } else { BASE - days * DAY },
        size_gb,
        genre: genre.into(),
        cover_url: None,
        banner_url: None,
        install_path: None,
        description: None,
        ach: if installed && playtime_min > 1000 { Some(((playtime_min / 100).min(60), 60)) } else { None },
        igdb_slug: None,
        igdb_id: None,
    }).collect()
}

/// Bibliothèque fictive (24 jeux), triée comme `library::load_all`.
pub fn games() -> Vec<Game> {
    let mut g = build(Platform::Steam, "steam-", &STEAM);
    g.extend(build(Platform::BattleNet, "bnet-", &BNET));
    g.extend(build(Platform::Epic, "epic-", &EPIC));
    g.extend(build(Platform::Gog, "gog-", &GOG));
    g.sort_by(|a, b| b.last_played.cmp(&a.last_played).then(a.title.cmp(&b.title)));
    g
}

/// Favoris fictifs.
pub fn favorites() -> HashSet<String> {
    ["steam-1245620", "steam-1086940", "bnet-wow", "epic-rocketleague", "gog-discoelysium"].into_iter().map(String::from).collect()
}

/// Collections, étiquettes et jeux masqués fictifs (en mémoire uniquement).
pub fn collections() -> Collections {
    let mut c = Collections::default();
    let rpg = c.create_collection("RPG").expect("nom valide");
    for id in ["steam-1091500", "steam-1245620", "steam-292030", "steam-1086940", "gog-discoelysium", "gog-fallout2", "gog-witcher2"] { c.add_to_collection(&rpg, id); }
    let coop = c.create_collection("À finir cet hiver").expect("nom valide");
    for id in ["steam-1145360", "bnet-d4", "epic-controlultimate", "steam-620"] { c.add_to_collection(&coop, id); }
    let multi = c.create_collection("Multijoueur").expect("nom valide");
    for id in ["bnet-wow", "bnet-ow", "epic-fortnite", "epic-rocketleague", "steam-730"] { c.add_to_collection(&multi, id); }
    for (id, tag) in [("steam-1091500", "Cyberpunk"), ("steam-1245620", "Souls-like"), ("steam-1145360", "Indé"), ("steam-413150", "Détente"), ("gog-gwent", "Cartes"), ("bnet-hs", "Cartes")] {
        c.add_tag(id, tag);
    }
    for id in ["steam-730", "epic-gtav"] { c.toggle_hidden(id); }
    c
}

#[cfg(test)]
mod tests {
    use super::*;

    fn count(g: &[Game], p: Platform) -> usize { g.iter().filter(|x| x.platform == p).count() }

    #[test]
    fn only_the_exact_value_enables_the_fixture() {
        assert!(is_enabled(Some("1")));
        for v in [None, Some(""), Some("0"), Some("true"), Some("yes"), Some("11"), Some(" 1"), Some("1 ")] { assert!(!is_enabled(v), "{v:?}"); }
    }

    #[test]
    fn library_has_24_games_spread_over_the_four_stores() {
        let g = games();
        assert_eq!(g.len(), 24);
        assert_eq!((count(&g, Platform::Steam), count(&g, Platform::BattleNet), count(&g, Platform::Epic), count(&g, Platform::Gog)), (9, 5, 5, 5));
        let ids: HashSet<&str> = g.iter().map(|x| x.id.as_str()).collect();
        assert_eq!(ids.len(), g.len(), "ids uniques");
    }

    #[test]
    fn library_mixes_installed_titles_lengths_and_never_uses_the_network() {
        let g = games();
        let installed = g.iter().filter(|x| x.installed).count();
        assert!(installed > 5 && installed < g.len() - 5);
        assert!(g.iter().all(|x| x.cover_url.is_none() && x.banner_url.is_none()), "aucune URL d'image : aucun réseau");
        assert!(g.iter().any(|x| x.title.len() > 45) && g.iter().any(|x| x.title.len() < 6));
        assert!(g.iter().any(|x| x.last_played == 0) && g.iter().any(|x| x.last_played > 0));
        assert!(g.iter().any(|x| x.playtime_min == 0) && g.iter().any(|x| x.playtime_min > 10_000));
        assert!(g.windows(2).all(|w| w[0].last_played >= w[1].last_played), "tri par dernière partie");
    }

    #[test]
    fn output_is_deterministic() {
        let key = |g: Vec<Game>| g.into_iter().map(|x| (x.id, x.title, x.last_played, x.playtime_min, x.installed)).collect::<Vec<_>>();
        assert_eq!(key(games()), key(games()));
        assert_eq!(collections(), collections());
        assert_eq!(favorites(), favorites());
    }

    #[test]
    fn collections_tags_and_hidden_reference_existing_games() {
        let ids: HashSet<String> = games().into_iter().map(|g| g.id).collect();
        let c = collections();
        assert_eq!(c.collections.len(), 3);
        assert_eq!(c.hidden.len(), 2);
        assert!(c.tags.len() >= 4);
        assert!(c.collections.iter().all(|x| !x.games.is_empty() && x.games.iter().all(|g| ids.contains(g))));
        assert!(c.hidden.iter().chain(c.tags.keys()).all(|g| ids.contains(g)));
        assert!(favorites().iter().all(|f| ids.contains(f)));
    }
}
