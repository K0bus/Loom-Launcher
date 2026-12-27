//! Rapprochement de titres entre magasins : normalisation, détection de doublons
//! inter-plateformes et filtrage heuristique des entrées qui ne sont pas des jeux.
//! Fonctions pures, sans I/O.

// Moteur de rapprochement pas encore branché sur la bibliothèque (seul `looks_like_non_game` l'est) ;
// il est couvert par ses tests unitaires.
#![allow(dead_code)]

use crate::library::Game;

/// Suites de mots (déjà normalisés) qui désignent une édition commerciale du même jeu.
/// "remastered" / "remake" ne figurent volontairement pas ici : ce sont des produits distincts.
const EDITION_PHRASES: &[&[&str]] = &[
    &["game", "of", "the", "year", "edition"],
    &["game", "of", "the", "year"],
    &["goty", "edition"],
    &["goty"],
    &["definitive", "edition"],
    &["complete", "edition"],
    &["deluxe", "edition"],
    &["digital", "deluxe", "edition"],
    &["digital", "deluxe"],
    &["ultimate", "edition"],
    &["enhanced", "edition"],
    &["special", "edition"],
    &["standard", "edition"],
    &["collectors", "edition"],
    &["anniversary", "edition"],
    &["gold", "edition"],
    &["premium", "edition"],
    &["legendary", "edition"],
    &["directors", "cut"],
];

fn roman_to_digit(t: &str) -> Option<&'static str> {
    // "i" et "x" seuls sont trop ambigus : ignorés.
    Some(match t {
        "ii" => "2",
        "iii" => "3",
        "iv" => "4",
        "v" => "5",
        "vi" => "6",
        "vii" => "7",
        "viii" => "8",
        "ix" => "9",
        _ => return None,
    })
}

fn tokens(s: &str) -> Vec<String> {
    let mut cleaned = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '™' | '®' | '©' | '\'' | '’' | '`' => {}
            '&' => cleaned.push_str(" and "),
            c if c.is_alphanumeric() => cleaned.extend(c.to_lowercase()),
            _ => cleaned.push(' '),
        }
    }
    cleaned.split_whitespace().map(str::to_owned).collect()
}

/// Forme canonique d'un titre pour la comparaison entre magasins.
pub fn normalize_title(title: &str) -> String {
    let mut toks = tokens(title);
    // Retire les éditions commerciales (n'importe où, la plus longue phrase d'abord).
    let mut phrases: Vec<&&[&str]> = EDITION_PHRASES.iter().collect();
    phrases.sort_by_key(|p| std::cmp::Reverse(p.len()));
    let mut i = 0;
    let mut out: Vec<String> = Vec::with_capacity(toks.len());
    while i < toks.len() {
        if i > 0 {
            if let Some(p) = phrases.iter().find(|p| toks.len() - i >= p.len() && p.iter().zip(&toks[i..]).all(|(a, b)| a == b)) {
                i += p.len();
                continue;
            }
        }
        out.push(std::mem::take(&mut toks[i]));
        i += 1;
    }
    if out.len() > 1 && out[0] == "the" {
        out.remove(0);
    }
    // Chiffres romains -> arabes (sauf en première position : "V Rising" reste intact).
    for (i, t) in out.iter_mut().enumerate() {
        if i > 0 {
            if let Some(d) = roman_to_digit(t) {
                *t = d.to_string();
            }
        }
    }
    out.join(" ")
}

/// Deux titres désignent-ils le même jeu ?
pub fn same_game(a: &str, b: &str) -> bool {
    let (na, nb) = (normalize_title(a), normalize_title(b));
    !na.is_empty() && na == nb
}

/// Groupes d'identifiants de jeux identiques présents dans au moins deux magasins différents.
/// L'ordre des groupes suit la première apparition ; les ids gardent l'ordre d'entrée.
pub fn cross_store_duplicates(games: &[Game]) -> Vec<Vec<String>> {
    let mut order: Vec<String> = Vec::new();
    let mut by_key: std::collections::HashMap<String, Vec<&Game>> = std::collections::HashMap::new();
    for g in games {
        let k = normalize_title(&g.title);
        if k.is_empty() {
            continue;
        }
        by_key.entry(k.clone()).or_insert_with(|| {
            order.push(k.clone());
            Vec::new()
        });
        by_key.get_mut(&k).unwrap().push(g);
    }
    order
        .into_iter()
        .filter_map(|k| {
            let v = &by_key[&k];
            let multi_store = v.iter().any(|g| g.platform != v[0].platform);
            multi_store.then(|| v.iter().map(|g| g.id.clone()).collect())
        })
        .collect()
}

const NON_GAME_WORDS: &[&str] = &["soundtrack", "ost", "sdk", "demo", "artbook", "dlc", "redistributables", "redistributable"];
const NON_GAME_PHRASES: &[&[&str]] = &[
    &["dedicated", "server"],
    &["season", "pass"],
    &["art", "book"],
    &["original", "score"],
    &["steam", "linux", "runtime"],
    &["steamworks", "common"],
    &["proton"],
    &["authoring", "tools"],
    &["modding", "tools"],
];

/// Heuristique de repli quand le type Steam est inconnu : vrai si le nom évoque une bande
/// originale, un serveur dédié, un SDK, une démo, un DLC ou un outil Steam. Les playtests
/// restent des jeux.
pub fn looks_like_non_game(name: &str) -> bool {
    let t = tokens(name);
    if t.iter().any(|w| NON_GAME_WORDS.contains(&w.as_str())) {
        return true;
    }
    NON_GAME_PHRASES.iter().any(|p| t.windows(p.len()).any(|w| w.iter().zip(p.iter()).all(|(a, b)| a == b)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::Platform;

    fn game(id: &str, title: &str, platform: Platform) -> Game {
        Game { id: id.into(), title: title.into(), subtitle: String::new(), platform, installed: false, playtime_min: 0, last_played: 0, size_gb: 0.0,
            genre: String::new(), cover_url: None, banner_url: None, install_path: None, description: None, ach: None, igdb_slug: None, igdb_id: None }
    }

    #[test]
    fn strips_symbols_and_case() {
        assert_eq!(normalize_title("The Witcher® 3: Wild Hunt™"), "witcher 3 wild hunt");
        assert_eq!(normalize_title("  DOOM   (2016) "), "doom 2016");
        assert_eq!(normalize_title("Assassin’s Creed"), "assassins creed");
    }

    #[test]
    fn ampersand_and_roman_numerals() {
        assert!(same_game("Command & Conquer", "Command and Conquer"));
        assert!(same_game("Final Fantasy VII", "Final Fantasy 7"));
        assert_eq!(normalize_title("V Rising"), "v rising");
        assert_eq!(normalize_title("Diablo II: Resurrected"), "diablo 2 resurrected");
    }

    #[test]
    fn editions_are_collapsed() {
        for v in [
            "Fallout 4: Game of the Year Edition",
            "Fallout 4 - GOTY Edition",
            "Fallout 4 Deluxe Edition",
            "FALLOUT 4 (Definitive Edition)",
            "Fallout 4",
        ] {
            assert!(same_game(v, "Fallout 4"), "{v}");
        }
        assert!(same_game("Skyrim Special Edition", "Skyrim"));
        assert!(same_game("Dark Souls: Remastered", "Dark Souls: Remastered"));
    }

    #[test]
    fn remastered_and_sequels_stay_distinct() {
        assert!(!same_game("Dark Souls", "Dark Souls Remastered"));
        assert!(!same_game("Diablo II", "Diablo II: Resurrected"));
        assert!(!same_game("Portal", "Portal 2"));
        assert!(!same_game("Fallout 3", "Fallout 4"));
        assert!(!same_game("", ""));
    }

    #[test]
    fn edition_word_alone_is_not_stripped_from_start() {
        assert_eq!(normalize_title("Goty"), "goty");
    }

    #[test]
    fn cross_store_groups() {
        let games = vec![
            game("steam-1", "Diablo® III", Platform::Steam),
            game("bnet-d3", "Diablo 3", Platform::BattleNet),
            game("steam-2", "Portal", Platform::Steam),
            game("steam-3", "Portal", Platform::Steam), // même magasin : ignoré
            game("steam-4", "Overwatch 2", Platform::Steam),
            game("bnet-ow", "Overwatch® 2", Platform::BattleNet),
            game("bnet-wow", "World of Warcraft", Platform::BattleNet),
        ];
        let g = cross_store_duplicates(&games);
        assert_eq!(g, vec![vec!["steam-1".to_string(), "bnet-d3".into()], vec!["steam-4".into(), "bnet-ow".into()]]);
    }

    #[test]
    fn non_game_fixture() {
        let non_games = [
            "Half-Life 2 Soundtrack",
            "DOOM Eternal - Original Soundtrack",
            "Hades OST",
            "Valheim Dedicated Server",
            "Counter-Strike Dedicated Server",
            "Source SDK Base 2013",
            "Unreal Development Kit SDK",
            "Cyberpunk 2077 Demo",
            "Some Game - Demo",
            "Elden Ring Season Pass",
            "Stardew Valley Digital Art Book",
            "Some Game Artbook",
            "Steam Linux Runtime 3.0 (sniper)",
            "Proton 9.0",
            "Steamworks Common Redistributables",
            "Awesome Game DLC",
        ];
        for n in non_games {
            assert!(looks_like_non_game(n), "devrait être filtré : {n}");
        }
    }

    #[test]
    fn real_games_are_kept() {
        let games = [
            "Portal 2",
            "Deep Rock Galactic",
            "Helldivers 2 Playtest",
            "Baldur's Gate 3 Playtest",
            "Demolition Derby",
            "Demon's Souls",
            "Fallout 4: Game of the Year Edition",
            "Dark Souls Remastered",
            "Ghost of Tsushima DIRECTOR'S CUT",
            "Serverless Adventures",
            "The Sims 4 Deluxe Edition",
            "Hitman: World of Assassination",
        ];
        for n in games {
            assert!(!looks_like_non_game(n), "ne devrait pas être filtré : {n}");
        }
    }
}
