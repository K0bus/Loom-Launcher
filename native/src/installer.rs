//! Plans d'installation des lanceurs (Steam, Battle.net, Epic, GOG) — MODE SIMULATION UNIQUEMENT.
//! Le planificateur est pur : il prend un `LauncherStatus` et un `SystemInfo` injectables et produit
//! une liste d'étapes. Les commandes privilégiées passent par `pkexec` (polkit), jamais `sudo`, et
//! toutes les commandes sont des vecteurs d'arguments (aucune chaîne shell). Rien n'est exécuté,
//! téléchargé ni installé : `execute` refuse toute exécution réelle.

use crate::launchers::{Launcher, LauncherStatus};
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Distro { Dnf, Apt, Unknown }

/// Description de la machine, injectable pour les tests.
#[derive(Debug, Clone)]
pub struct SystemInfo {
    pub distro: Distro,
    pub distro_id: String,
    pub arch: String,
    pub home: PathBuf,
    pub has_pkexec: bool,
    pub has_flatpak: bool,
    pub has_dnf: bool,
    pub has_apt: bool,
    pub has_legendary: bool,
    pub has_pipx: bool,
}

/// Famille de paquets déduite de `ID` / `ID_LIKE` d'un `/etc/os-release`.
pub fn distro_from_os_release(text: &str) -> (Distro, String) {
    let mut id = String::new();
    let mut like = String::new();
    for line in text.lines() {
        let Some((k, v)) = line.split_once('=') else { continue };
        let v = v.trim().trim_matches('"').to_lowercase();
        match k.trim() { "ID" => id = v, "ID_LIKE" => like = v, _ => {} }
    }
    let all: Vec<&str> = std::iter::once(id.as_str()).chain(like.split_whitespace()).collect();
    let distro = if all.iter().any(|d| matches!(*d, "fedora" | "nobara" | "rhel" | "centos")) { Distro::Dnf }
        else if all.iter().any(|d| matches!(*d, "debian" | "ubuntu")) { Distro::Apt }
        else { Distro::Unknown };
    (distro, id)
}

impl SystemInfo {
    /// Lecture seule : `/etc/os-release` et présence d'exécutables dans le PATH.
    pub fn detect() -> Self {
        let env = crate::launchers::Env::system();
        let has = |n: &str| env.bin_dirs.iter().any(|d| d.join(n).is_file());
        let (distro, distro_id) = distro_from_os_release(&std::fs::read_to_string("/etc/os-release").unwrap_or_default());
        Self {
            distro, distro_id, arch: std::env::consts::ARCH.to_string(), home: env.home.clone(),
            has_pkexec: has("pkexec"), has_flatpak: has("flatpak"), has_dnf: has("dnf"), has_apt: has("apt-get"),
            has_legendary: has("legendary"), has_pipx: has("pipx"),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum StepKind {
    /// Commande exécutée via polkit : `argv[0]` est toujours `pkexec`.
    Privileged { argv: Vec<String> },
    User { argv: Vec<String> },
    Download { url: String, sha256: Option<String>, dest: PathBuf },
    CreatePrefix { path: PathBuf, runner: String, env: Vec<(String, String)> },
    Note,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Step { pub description: String, pub kind: StepKind }

#[derive(Debug, Clone, PartialEq)]
pub struct InstallPlan { pub launcher: Launcher, pub steps: Vec<Step>, pub summary: String }

impl InstallPlan {
    pub fn is_noop(&self) -> bool { self.steps.iter().all(|s| s.kind == StepKind::Note) }
}

/// Nom de paquet autorisé : minuscules, chiffres, `+ . -`, 1 à 64 caractères, premier caractère alphanumérique.
pub fn validate_package(name: &str) -> Result<&str, String> {
    let ok = !name.is_empty() && name.len() <= 64
        && name.chars().next().is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '+' | '.' | '-'));
    if ok { Ok(name) } else { Err(format!("nom de paquet refusé : {name:?}")) }
}

fn strs(v: &[&str]) -> Vec<String> { v.iter().map(|s| s.to_string()).collect() }

fn note(d: impl Into<String>) -> Step { Step { description: d.into(), kind: StepKind::Note } }
fn user(d: impl Into<String>, argv: &[&str]) -> Step { Step { description: d.into(), kind: StepKind::User { argv: strs(argv) } } }
fn priv_step(d: impl Into<String>, argv: Vec<String>) -> Step {
    let mut full = vec!["pkexec".to_string()];
    full.extend(argv);
    Step { description: d.into(), kind: StepKind::Privileged { argv: full } }
}

/// `pkexec dnf|apt-get install -y <pkgs>` ; les noms passent par la liste blanche.
fn install_pkgs(sys: &SystemInfo, pkgs: &[&str]) -> Option<Step> {
    let mut argv = match sys.distro {
        Distro::Dnf => strs(&["dnf", "install", "-y"]),
        Distro::Apt => strs(&["apt-get", "install", "-y"]),
        Distro::Unknown => return None,
    };
    for p in pkgs { argv.push(validate_package(p).ok()?.to_string()); }
    Some(priv_step(format!("Installer {} via le gestionnaire de paquets (authentification polkit)", pkgs.join(", ")), argv))
}

fn flatpak_steps(sys: &SystemInfo, app: &str, label: &str, out: &mut Vec<Step>) {
    if !sys.has_flatpak {
        if let Some(s) = install_pkgs(sys, &["flatpak"]) { out.push(s); }
        else { out.push(note("Flatpak est absent et la distribution n'est pas reconnue : installez-le manuellement.")); return; }
    }
    out.push(user("Ajouter le dépôt Flathub (utilisateur)", &["flatpak", "remote-add", "--user", "--if-not-exists", "flathub", "https://dl.flathub.org/repo/flathub.flatpakrepo"]));
    out.push(user(format!("Installer {label} en Flatpak (utilisateur)"), &["flatpak", "install", "--user", "-y", "flathub", app]));
}

fn plan_steam(st: &LauncherStatus, sys: &SystemInfo) -> (Vec<Step>, String) {
    let mut v = Vec::new();
    if sys.arch != "x86_64" { v.push(note(format!("Architecture {} : Steam n'est publié que pour x86_64.", sys.arch))); return (v, "Steam non installable sur cette architecture".into()); }
    let _ = st;
    match sys.distro {
        Distro::Dnf => {
            v.push(note("Le paquet `steam` vient de RPM Fusion (free + nonfree) : activez-le au préalable (déjà fait sur Nobara)."));
            v.extend(install_pkgs(sys, &["steam"]));
        }
        Distro::Apt => {
            v.push(note("Active l'architecture i386 et le dépôt multiverse/non-free si nécessaire (steam-installer)."));
            v.extend(install_pkgs(sys, &["steam-installer"]));
        }
        Distro::Unknown => {
            v.push(note("Distribution non reconnue : le Flatpak est la seule option automatisable (moins performant que le paquet natif)."));
            flatpak_steps(sys, "com.valvesoftware.Steam", "Steam", &mut v);
        }
    }
    (v, "Steam : paquet natif (performances maximales), Flatpak en dernier recours".into())
}

fn plan_battlenet(st: &LauncherStatus, sys: &SystemInfo) -> (Vec<Step>, String) {
    let mut v = Vec::new();
    let _ = st;
    if sys.arch != "x86_64" { v.push(note(format!("Architecture {} : Battle.net n'est pas pris en charge.", sys.arch))); return (v, "Battle.net non installable sur cette architecture".into()); }
    let prefix = sys.home.join("Games/battlenet");
    let proton_dir = sys.home.join(".local/share/loom/proton");
    let archive = sys.home.join(".cache/loom/GE-Proton-latest.tar.gz");
    let setup = sys.home.join(".cache/loom/Battle.net-Setup.exe");
    v.push(note("Préfixe dédié : GE-Proton (DXVK et VKD3D-Proton inclus) évite tout paquet wine système."));
    v.push(user("Créer les dossiers de travail", &["mkdir", "-p", &proton_dir.to_string_lossy(), &sys.home.join(".cache/loom").to_string_lossy()]));
    v.push(Step {
        description: "Télécharger la dernière version de GE-Proton (asset .tar.gz de la release GitHub ; version et empreinte .sha512sum résolues à l'exécution)".into(),
        kind: StepKind::Download { url: "https://api.github.com/repos/GloriousEggroll/proton-ge-custom/releases/latest".into(), sha256: None, dest: archive.clone() },
    });
    v.push(user("Extraire GE-Proton dans le dossier Loom", &["tar", "-xf", &archive.to_string_lossy(), "-C", &proton_dir.to_string_lossy()]));
    let env = vec![
        ("WINEDEBUG".to_string(), "-all".to_string()),
        ("WINEESYNC".into(), "1".into()),
        ("WINEFSYNC".into(), "1".into()),
        ("DXVK_ASYNC".into(), "1".into()),
        ("STEAM_COMPAT_DATA_PATH".into(), prefix.to_string_lossy().into_owned()),
    ];
    v.push(Step {
        description: "Créer le préfixe Wine dédié (WINEDEBUG=-all, esync/fsync activés)".into(),
        kind: StepKind::CreatePrefix { path: prefix.clone(), runner: "GE-Proton (dernière version)".into(), env },
    });
    v.push(Step {
        description: "Télécharger Battle.net-Setup depuis Blizzard (aucune empreinte publiée : vérifiez la signature du fichier)".into(),
        kind: StepKind::Download { url: "https://www.battle.net/download/getInstallerForGame?os=win&gameProgram=BATTLENET_APP&version=Live".into(), sha256: None, dest: setup.clone() },
    });
    v.push(user("Lancer l'installateur Battle.net dans le préfixe via Proton", &[
        "env", "WINEDEBUG=-all", "WINEESYNC=1", "WINEFSYNC=1",
        &format!("STEAM_COMPAT_DATA_PATH={}", prefix.display()),
        &format!("STEAM_COMPAT_CLIENT_INSTALL_PATH={}", sys.home.join(".local/share/Steam").display()),
        &proton_dir.join("GE-Proton-latest/proton").to_string_lossy(), "run", &setup.to_string_lossy(),
    ]));
    (v, "Battle.net : préfixe dédié GE-Proton (DXVK/VKD3D, esync/fsync)".into())
}

fn plan_epic(st: &LauncherStatus, sys: &SystemInfo) -> (Vec<Step>, String) {
    let mut v = Vec::new();
    let _ = st;
    if sys.has_legendary {
        return (vec![note("legendary est déjà présent : rien à faire.")], "Epic : legendary déjà installé".into());
    }
    v.push(note("legendary (CLI léger) est préféré à Heroic : moins de ressources, même backend Epic."));
    if sys.has_pipx {
        v.push(user("Installer legendary avec pipx (utilisateur)", &["pipx", "install", "legendary-gl"]));
    } else if let Some(s) = install_pkgs(sys, &["pipx"]) {
        v.push(s);
        v.push(user("Installer legendary avec pipx (utilisateur)", &["pipx", "install", "legendary-gl"]));
    } else {
        let dest = sys.home.join(".local/bin/legendary");
        v.push(Step {
            description: "Télécharger legendary (binaire de la dernière release GitHub ; empreinte non publiée)".into(),
            kind: StepKind::Download { url: "https://github.com/derrod/legendary/releases/latest/download/legendary".into(), sha256: None, dest: dest.clone() },
        });
        v.push(user("Rendre legendary exécutable", &["chmod", "755", &dest.to_string_lossy()]));
    }
    (v, "Epic : legendary de préférence à Heroic".into())
}

fn plan_gog(st: &LauncherStatus, sys: &SystemInfo) -> (Vec<Step>, String) {
    let mut v = Vec::new();
    let _ = st;
    v.push(note("GOG passe par le backend gogdl embarqué dans Heroic (aucun client GOG Galaxy natif sous Linux)."));
    flatpak_steps(sys, "com.heroicgameslauncher.hgl", "Heroic (backend gogdl)", &mut v);
    (v, "GOG : Heroic / gogdl".into())
}

/// Planificateur pur : aucune entrée/sortie, aucune exécution.
pub fn plan_install(launcher: Launcher, status: &LauncherStatus, sys: &SystemInfo) -> InstallPlan {
    if status.installed {
        return InstallPlan {
            launcher,
            steps: vec![note(format!("{} est déjà installé ({}) : rien à faire.", launcher.label(), status.method.label()))],
            summary: format!("{} : à jour, rien à faire", launcher.label()),
        };
    }
    let (mut steps, summary) = match launcher {
        Launcher::Steam => plan_steam(status, sys),
        Launcher::BattleNet => plan_battlenet(status, sys),
        Launcher::Epic => plan_epic(status, sys),
        Launcher::Gog => plan_gog(status, sys),
    };
    if !sys.has_pkexec && steps.iter().any(|s| matches!(s.kind, StepKind::Privileged { .. })) {
        steps.insert(0, note("pkexec (polkit) est introuvable : les étapes privilégiées ne pourront pas être exécutées."));
    }
    let missing_pm = match sys.distro { Distro::Dnf => !sys.has_dnf, Distro::Apt => !sys.has_apt, Distro::Unknown => false };
    if missing_pm && steps.iter().any(|s| matches!(s.kind, StepKind::Privileged { .. })) {
        steps.insert(0, note("Le gestionnaire de paquets attendu (dnf/apt-get) est introuvable dans le PATH."));
    }
    InstallPlan { launcher, steps, summary }
}

fn shown(argv: &[String]) -> String {
    argv.iter().map(|a| if a.is_empty() || a.contains(' ') { format!("{a:?}") } else { a.clone() }).collect::<Vec<_>>().join(" ")
}

pub fn render(plan: &InstallPlan) -> String {
    let mut out = format!("Plan d'installation — {} (simulation)\n{}\n", plan.launcher.label(), plan.summary);
    if plan.is_noop() { out.push_str("Aucune action à effectuer.\n"); }
    for (i, s) in plan.steps.iter().enumerate() {
        let n = i + 1;
        match &s.kind {
            StepKind::Privileged { argv } => out.push_str(&format!("{n}. [admin · polkit] {}\n     $ {}\n", s.description, shown(argv))),
            StepKind::User { argv } => out.push_str(&format!("{n}. [utilisateur] {}\n     $ {}\n", s.description, shown(argv))),
            StepKind::Download { url, sha256, dest } => out.push_str(&format!(
                "{n}. [téléchargement] {}\n     {url}\n     -> {}\n     sha256 : {}\n", s.description, dest.display(), sha256.as_deref().unwrap_or("non fourni"))),
            StepKind::CreatePrefix { path, runner, env } => {
                out.push_str(&format!("{n}. [préfixe] {}\n     dossier : {}\n     runner : {runner}\n", s.description, path.display()));
                for (k, v) in env { out.push_str(&format!("     {k}={v}\n")); }
            }
            StepKind::Note => out.push_str(&format!("{n}. [note] {}\n", s.description)),
        }
    }
    out
}

/// Garde-fou : l'exécution réelle n'est pas implémentée à cette étape.
pub fn execute(plan: &InstallPlan, dry_run: bool) -> Result<String, String> {
    if dry_run || crate::launch::dry_run() { Ok(render(plan)) }
    else { Err("exécution réelle non activée : mode simulation uniquement".into()) }
}

/// `steam|battlenet|epic|gog|all` -> lanceurs ciblés.
pub fn parse_target(s: &str) -> Result<Vec<Launcher>, String> {
    match s.to_lowercase().as_str() {
        "steam" => Ok(vec![Launcher::Steam]),
        "battlenet" | "battle.net" | "bnet" => Ok(vec![Launcher::BattleNet]),
        "epic" => Ok(vec![Launcher::Epic]),
        "gog" => Ok(vec![Launcher::Gog]),
        "all" => Ok(vec![Launcher::Steam, Launcher::BattleNet, Launcher::Epic, Launcher::Gog]),
        o => Err(format!("lanceur inconnu : {o} (steam|battlenet|epic|gog|all)")),
    }
}

/// Plan rendu pour un ou plusieurs lanceurs, à partir de la détection réelle (lecture seule).
pub fn render_for(targets: &[Launcher]) -> String {
    let sys = SystemInfo::detect();
    let header = format!("Système : {} ({}), pkexec : {}", sys.distro_id, sys.arch, if sys.has_pkexec { "oui" } else { "non" });
    let statuses = crate::launchers::detect_all();
    let mut parts = Vec::new();
    for l in targets {
        if let Some(st) = statuses.iter().find(|s| s.launcher == *l) {
            let plan = plan_install(*l, st, &sys);
            parts.push(execute(&plan, true).unwrap_or_else(|e| e));
        }
    }
    format!("{header}\n\n{}", parts.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launchers::InstallMethod;

    fn sys(distro: Distro) -> SystemInfo {
        SystemInfo { distro, distro_id: "x".into(), arch: "x86_64".into(), home: PathBuf::from("/home/t"),
            has_pkexec: true, has_flatpak: false, has_dnf: distro == Distro::Dnf, has_apt: distro == Distro::Apt,
            has_legendary: false, has_pipx: false }
    }
    fn missing(l: Launcher) -> LauncherStatus {
        LauncherStatus { launcher: l, installed: false, method: InstallMethod::None, version: None, path: None, notes: vec![] }
    }
    const ALL: [Launcher; 4] = [Launcher::Steam, Launcher::BattleNet, Launcher::Epic, Launcher::Gog];
    fn argvs(p: &InstallPlan) -> Vec<&Vec<String>> {
        p.steps.iter().filter_map(|s| match &s.kind { StepKind::Privileged { argv } | StepKind::User { argv } => Some(argv), _ => None }).collect()
    }

    #[test]
    fn os_release_parsing() {
        assert_eq!(distro_from_os_release("ID=nobara\nID_LIKE=\"rhel centos fedora\"").0, Distro::Dnf);
        assert_eq!(distro_from_os_release("ID=fedora").0, Distro::Dnf);
        assert_eq!(distro_from_os_release("ID=ubuntu\nID_LIKE=debian").0, Distro::Apt);
        assert_eq!(distro_from_os_release("ID=linuxmint\nID_LIKE=\"ubuntu debian\"").0, Distro::Apt);
        assert_eq!(distro_from_os_release("ID=arch").0, Distro::Unknown);
    }

    #[test]
    fn steam_per_distro() {
        let p = plan_install(Launcher::Steam, &missing(Launcher::Steam), &sys(Distro::Dnf));
        assert!(argvs(&p).contains(&&strs(&["pkexec", "dnf", "install", "-y", "steam"])));
        let p = plan_install(Launcher::Steam, &missing(Launcher::Steam), &sys(Distro::Apt));
        assert!(argvs(&p).contains(&&strs(&["pkexec", "apt-get", "install", "-y", "steam-installer"])));
        let mut u = sys(Distro::Unknown); u.has_flatpak = true;
        let p = plan_install(Launcher::Steam, &missing(Launcher::Steam), &u);
        assert!(argvs(&p).iter().any(|a| a.contains(&"com.valvesoftware.Steam".to_string())));
    }

    #[test]
    fn battlenet_uses_dedicated_prefix() {
        let p = plan_install(Launcher::BattleNet, &missing(Launcher::BattleNet), &sys(Distro::Unknown));
        assert!(p.steps.iter().any(|s| matches!(&s.kind, StepKind::CreatePrefix { env, .. } if env.contains(&("WINEDEBUG".into(), "-all".into())))));
        assert!(p.steps.iter().any(|s| matches!(&s.kind, StepKind::Download { url, .. } if url.contains("battle.net"))));
        assert!(p.steps.iter().any(|s| matches!(&s.kind, StepKind::Download { url, .. } if url.contains("proton-ge-custom"))));
        assert!(!p.steps.iter().any(|s| matches!(s.kind, StepKind::Privileged { .. })));
    }

    #[test]
    fn epic_prefers_legendary() {
        let p = plan_install(Launcher::Epic, &missing(Launcher::Epic), &sys(Distro::Dnf));
        assert!(argvs(&p).contains(&&strs(&["pkexec", "dnf", "install", "-y", "pipx"])));
        assert!(argvs(&p).contains(&&strs(&["pipx", "install", "legendary-gl"])));
        let p = plan_install(Launcher::Epic, &missing(Launcher::Epic), &sys(Distro::Unknown));
        assert!(p.steps.iter().any(|s| matches!(&s.kind, StepKind::Download { url, .. } if url.contains("legendary"))));
        let mut s = sys(Distro::Apt); s.has_legendary = true;
        assert!(plan_install(Launcher::Epic, &missing(Launcher::Epic), &s).is_noop());
    }

    #[test]
    fn gog_uses_heroic_flatpak() {
        let mut s = sys(Distro::Unknown); s.has_flatpak = true;
        let p = plan_install(Launcher::Gog, &missing(Launcher::Gog), &s);
        assert!(argvs(&p).iter().any(|a| a.contains(&"com.heroicgameslauncher.hgl".to_string())));
        let p = plan_install(Launcher::Gog, &missing(Launcher::Gog), &sys(Distro::Dnf));
        assert!(argvs(&p).contains(&&strs(&["pkexec", "dnf", "install", "-y", "flatpak"])));
    }

    #[test]
    fn already_installed_is_noop() {
        for l in ALL {
            let mut st = missing(l);
            st.installed = true; st.method = InstallMethod::NativePackage;
            let p = plan_install(l, &st, &sys(Distro::Dnf));
            assert!(p.is_noop() && p.steps.len() == 1);
            assert!(p.summary.contains("rien à faire"));
        }
    }

    #[test]
    fn package_validation_rejects_injection() {
        assert!(validate_package("steam").is_ok());
        assert!(validate_package("steam-installer").is_ok());
        for bad in ["steam; rm -rf", "a b", "$(id)", "x|y", "`id`", "", "-steam", "Steam", "a&&b", "x\ny"] {
            assert!(validate_package(bad).is_err(), "{bad:?}");
        }
        assert!(install_pkgs(&sys(Distro::Dnf), &["steam; rm -rf"]).is_none());
    }

    #[test]
    fn argv_is_clean_and_privileged_uses_pkexec() {
        for d in [Distro::Dnf, Distro::Apt, Distro::Unknown] {
            for l in ALL {
                let p = plan_install(l, &missing(l), &sys(d));
                for s in &p.steps {
                    if let StepKind::Privileged { argv } = &s.kind {
                        assert_eq!(argv[0], "pkexec");
                        assert!(!argv.iter().any(|a| a == "sudo" || a == "sh" || a == "bash" || a == "-c"));
                    }
                }
                for a in argvs(&p).into_iter().flatten() {
                    assert!(!a.chars().any(|c| ";|&$`<>\n*?()".contains(c)), "{a:?}");
                }
            }
        }
    }

    #[test]
    fn missing_pkexec_is_flagged() {
        let mut s = sys(Distro::Dnf); s.has_pkexec = false;
        let p = plan_install(Launcher::Steam, &missing(Launcher::Steam), &s);
        assert!(p.steps[0].description.contains("pkexec"));
    }

    #[test]
    fn execute_never_runs_for_real() {
        let p = plan_install(Launcher::Steam, &missing(Launcher::Steam), &sys(Distro::Dnf));
        assert_eq!(execute(&p, true).unwrap(), render(&p));
        // Hors simulation (et sans LOOM_DRY_RUN) : toujours refusé.
        if !crate::launch::dry_run() {
            assert_eq!(execute(&p, false).unwrap_err(), "exécution réelle non activée : mode simulation uniquement");
        }
    }

    #[test]
    fn render_snapshot() {
        let p = plan_install(Launcher::Steam, &missing(Launcher::Steam), &sys(Distro::Dnf));
        let r = render(&p);
        assert!(r.starts_with("Plan d'installation — Steam (simulation)\n"));
        assert!(r.contains("2. [admin · polkit]"));
        assert!(r.contains("$ pkexec dnf install -y steam"));
        assert!(r.contains("[note]"));
    }

    #[test]
    fn target_parsing() {
        assert_eq!(parse_target("all").unwrap().len(), 4);
        assert_eq!(parse_target("BattleNet").unwrap(), vec![Launcher::BattleNet]);
        assert!(parse_target("steam; ls").is_err());
    }
}
