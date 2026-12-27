//! Résolution fiable des noms Steam : le manifest local (`appmanifest_*.acf`) ne couvre que les jeux
//! installés. Pour les autres (possédés/joués mais désinstallés) on interroge la boutique Steam une
//! seule fois par AppID, puis on garde le résultat sur disque. On en profite pour écarter les
//! éléments qui ne sont pas des jeux (outils, SDK, bandes-son, DLC…).

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Entry {
    /// `None` : la boutique ne connaît pas (ou plus) cet AppID.
    pub name: Option<String>,
    /// « game », « tool », « dlc », « music », « demo », « video »…
    pub kind: Option<String>,
    /// Date de la requête (secondes Unix) : sert à retenter les échecs plus tard.
    pub ts: i64,
}

static MEM: Mutex<Option<HashMap<String, Entry>>> = Mutex::new(None);
const RETRY_UNKNOWN_AFTER: i64 = 7 * 86_400;
/// Garde-fou : l'API boutique est limitée (~200 requêtes / 5 min).
const MAX_PER_RUN: usize = 150;

fn path() -> PathBuf {
    let d = dirs::data_local_dir().unwrap_or_else(|| PathBuf::from(".")).join("loom");
    let _ = std::fs::create_dir_all(&d);
    d.join("steam_names.json")
}

fn with<R>(f: impl FnOnce(&mut HashMap<String, Entry>) -> R) -> R {
    let mut g = MEM.lock().unwrap();
    let m = g.get_or_insert_with(|| std::fs::read_to_string(path()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default());
    f(m)
}

pub fn lookup(appid: &str) -> Option<Entry> { with(|m| m.get(appid).cloned()) }

/// Retire ™ ® © et les espaces superflus (« DOOM™ » → « DOOM »).
pub fn clean_title(raw: &str) -> String {
    let s: String = raw.chars().filter(|c| !matches!(c, '™' | '®' | '©')).collect();
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Vrai pour tout ce qui n'est pas un jeu lançable.
pub fn is_non_game(kind: &str) -> bool {
    !matches!(kind, "game" | "")
}

/// Nom à afficher pour un AppID dont le manifest ne donne rien : cache boutique > repli fourni.
pub fn resolved_name(appid: &str, fallback: &str) -> String {
    lookup(appid).and_then(|e| e.name).map(|n| clean_title(&n)).filter(|n| !n.is_empty()).unwrap_or_else(|| fallback.to_string())
}

pub fn is_placeholder(name: &str) -> bool { name.starts_with("Steam App ") }

/// AppID à interroger : jamais vus, ou inconnus depuis plus d'une semaine.
pub fn pending(appids: &[String], now: i64) -> Vec<String> {
    with(|m| appids.iter().filter(|a| match m.get(*a) {
        None => true,
        Some(e) => e.name.is_none() && now - e.ts > RETRY_UNKNOWN_AFTER,
    }).cloned().collect())
}

fn parse(appid: &str, v: &serde_json::Value, now: i64) -> Entry {
    let d = &v[appid];
    if d["success"].as_bool() != Some(true) { return Entry { name: None, kind: None, ts: now }; }
    Entry {
        name: d["data"]["name"].as_str().map(clean_title).filter(|n| !n.is_empty()),
        kind: d["data"]["type"].as_str().map(String::from),
        ts: now,
    }
}

/// Interroge la boutique pour les AppID inconnus. Retourne le nombre de noms résolus.
pub async fn resolve(client: &reqwest::Client, appids: &[String]) -> usize {
    let now = chrono::Utc::now().timestamp();
    let mut found = 0;
    for aid in pending(appids, now).into_iter().take(MAX_PER_RUN) {
        let url = format!("https://store.steampowered.com/api/appdetails?appids={aid}&filters=basic&l=english");
        let Ok(r) = client.get(url).send().await else { continue };
        if r.status().as_u16() == 429 { break; } // limite atteinte : on reprendra au prochain démarrage
        let Ok(v) = r.json::<serde_json::Value>().await else { continue };
        let e = parse(&aid, &v, now);
        if e.name.is_some() { found += 1; }
        with(|m| { m.insert(aid, e); let _ = std::fs::write(path(), serde_json::to_string(m).unwrap_or_default()); });
        tokio::time::sleep(std::time::Duration::from_millis(1600)).await;
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_are_cleaned() {
        assert_eq!(clean_title("DOOM™  Eternal®"), "DOOM Eternal");
        assert_eq!(clean_title("  Hades "), "Hades");
    }

    #[test]
    fn store_payload_is_parsed() {
        let ok = serde_json::json!({"211": {"success": true, "data": {"type": "tool", "name": "Source SDK"}}});
        let e = parse("211", &ok, 5);
        assert_eq!((e.name.as_deref(), e.kind.as_deref()), (Some("Source SDK"), Some("tool")));
        assert!(is_non_game(e.kind.as_deref().unwrap()));
        let gone = serde_json::json!({"1": {"success": false}});
        assert_eq!(parse("1", &gone, 5).name, None);
        assert!(!is_non_game("game"));
    }

    #[test]
    fn placeholders_are_detected() {
        assert!(is_placeholder("Steam App 123"));
        assert!(!is_placeholder("Hades"));
    }
}
