//! Plan de lancement commun à tous les lanceurs (Steam, Battle.net) et garde « un seul jeu à la fois ».

/// Commande entièrement résolue : rien n'est exécuté tant qu'on ne l'a pas demandé.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct LaunchPlan {
    pub program: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}

impl LaunchPlan {
    pub fn new(program: impl Into<String>, args: Vec<String>) -> Self {
        Self { program: program.into(), args, env: Vec::new() }
    }

    /// Ligne lisible (dry-run, audit, vue détail). Seul WINEPREFIX est affiché parmi l'environnement.
    pub fn describe(&self) -> String {
        let env: Vec<String> = self.env.iter().filter(|(k, _)| k == "WINEPREFIX").map(|(k, v)| format!("{k}={v:?}")).collect();
        let args: Vec<String> = self.args.iter().map(|a| if a.contains(' ') { format!("{a:?}") } else { a.clone() }).collect();
        let mut parts = env;
        parts.push(self.program.clone());
        parts.extend(args);
        parts.join(" ")
    }

    /// Prépare la commande tokio (programme, arguments, environnement).
    pub fn to_command(&self) -> tokio::process::Command {
        let mut c = tokio::process::Command::new(&self.program);
        c.args(&self.args);
        for (k, v) in &self.env { c.env(k, v); }
        c
    }

    /// Même chose en version bloquante (std).
    pub fn to_std_command(&self) -> std::process::Command {
        let mut c = std::process::Command::new(&self.program);
        c.args(&self.args);
        for (k, v) in &self.env { c.env(k, v); }
        c
    }
}

/// `LOOM_DRY_RUN=1` : les lanceurs affichent leur commande au lieu de l'exécuter.
pub fn dry_run() -> bool {
    std::env::var("LOOM_DRY_RUN").map(|v| v == "1" || v.eq_ignore_ascii_case("true")).unwrap_or(false)
}

/// Résultat de la vérification avant lancement.
#[derive(Debug, Clone, PartialEq)]
pub enum LaunchCheck {
    /// Aucun jeu en cours : on peut lancer.
    Free,
    /// Le jeu demandé tourne déjà.
    AlreadyRunning,
    /// Un autre jeu tourne (son identifiant).
    Conflict(String),
}

/// Compare les jeux en cours (`steam-…`, `bnet-…`) au jeu visé. Insensible à la casse.
pub fn conflicting_running(running: &[String], target: &str) -> LaunchCheck {
    if running.iter().any(|r| r.eq_ignore_ascii_case(target)) { return LaunchCheck::AlreadyRunning; }
    match running.iter().find(|r| !r.eq_ignore_ascii_case(target)) {
        Some(other) => LaunchCheck::Conflict(other.clone()),
        None => LaunchCheck::Free,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn describe_shows_prefix_program_and_quoted_args() {
        let mut p = LaunchPlan::new("wine", vec!["a b.exe".into(), "--x".into()]);
        p.env.push(("WINEPREFIX".into(), "/p".into()));
        p.env.push(("OTHER".into(), "1".into()));
        assert_eq!(p.describe(), "WINEPREFIX=\"/p\" wine \"a b.exe\" --x");
        assert_eq!(LaunchPlan::new("steam", vec!["steam://rungameid/1".into()]).describe(), "steam steam://rungameid/1");
    }

    #[test]
    fn nothing_running_is_free() {
        assert_eq!(conflicting_running(&[], "steam-1"), LaunchCheck::Free);
    }

    #[test]
    fn same_game_is_already_running() {
        let r = vec!["bnet-wowf".to_string()];
        assert_eq!(conflicting_running(&r, "bnet-WoWF"), LaunchCheck::AlreadyRunning);
    }

    #[test]
    fn other_game_conflicts() {
        let r = vec!["steam-730".to_string()];
        assert_eq!(conflicting_running(&r, "bnet-wow"), LaunchCheck::Conflict("steam-730".into()));
    }
}
