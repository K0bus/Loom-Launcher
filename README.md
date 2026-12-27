# Loom Launcher

Lanceur de jeux pour **Linux**, avec une interface native **Slint** (rendu Skia, Wayland/X11).
Il regroupe la bibliothèque Steam et Battle.net, un studio Minecraft, un gestionnaire de mods
(Bethesda, Nexus Mods via `nxm://`) et un moniteur matériel.

> Les versions précédentes reposaient sur Tauri + Vue 3 ; elles ont été remplacées par cette
> version native.

## Fonctionnalités

- **Bibliothèque unifiée** : jeux Steam (installés ou non) et Battle.net, favoris, filtres, recherche,
  métadonnées et jaquettes via IGDB (identifiants à saisir dans les paramètres).
- **Lancement** via Proton / Wine, avec options par jeu (GameMode, MangoHud, Gamescope, variables d'environnement).
- **Battle.net** : détection des jeux dans un préfixe Wine/Lutris, lancement de WoW et des autres titres.
- **Minecraft Studio** : instances, mods, mondes, serveurs, modpacks (Modrinth / CurseForge).
- **Modding** : moteur unifié (Bethesda, FOMOD, conflits, plugins) et gestionnaire de liens `nxm://`.
- **Monitoring** : GPU, processus, disques SMART, mises à jour DNF, réseau.
- Icône de zone de notification, instance unique.

## Installation

Les dépôts ci-dessous sont mis à jour à chaque release : `dnf upgrade` / `apt upgrade` suffisent
ensuite (l'application signale elle-même la commande à lancer quand une nouvelle version existe).

**Fedora / Nobara** (dépôt du projet, ou COPR) :

```bash
sudo curl -fsSL -o /etc/yum.repos.d/loom-launcher.repo https://k0bus.github.io/Loom-Launcher/loom-launcher.repo
sudo dnf install loom-launcher
# ou : sudo dnf copr enable k0bus/loom-launcher && sudo dnf install loom-launcher
```

**Debian / Ubuntu** :

```bash
curl -fsSL https://k0bus.github.io/Loom-Launcher/loom-launcher.gpg | sudo tee /usr/share/keyrings/loom-launcher.gpg >/dev/null
sudo curl -fsSL -o /etc/apt/sources.list.d/loom-launcher.list https://k0bus.github.io/Loom-Launcher/loom-launcher.list
sudo apt update && sudo apt install loom-launcher
```

**Autres distributions** : téléchargez le fichier depuis les
[releases](https://github.com/K0bus/Loom-Launcher/releases) : `.AppImage` (toutes distributions),
archive `.tar.gz` portable ou binaire brut. L'AppImage et le binaire portable **se mettent à jour
eux-mêmes** (téléchargement vérifié par SHA-256) ; désactivable dans Paramètres.

Mise en place des dépôts (mainteneur) : [packaging/REPOS.md](packaging/REPOS.md).

## Diagnostic

```bash
LOOM_DRY_RUN=1 loom-launcher --audit   # liste la bibliothèque et la commande de lancement de chaque jeu, sans rien lancer
loom-launcher --version
```

Avec `LOOM_DRY_RUN=1`, l'application affiche la commande de lancement au lieu de l'exécuter.

## Développement

Prérequis : Rust stable et les bibliothèques de développement (fontconfig, freetype, xkbcommon,
wayland, X11, EGL/GL, OpenSSL, D-Bus).

```bash
cd native
cargo run --locked      # lancer l'application
cargo test --locked     # tests
```

Sur NVIDIA/Wayland, préfixer avec `__NV_DISABLE_EXPLICIT_SYNC=1` si l'affichage pose problème.

Voir [CONTRIBUTING.md](CONTRIBUTING.md) pour contribuer (en anglais).

Organisation de `native/` :

| Chemin | Rôle |
|---|---|
| `ui/` | Interface Slint (fenêtre, vues, composants, thème) |
| `src/` | Logique de l'application (pages, paramètres, Steam, IGDB, monitoring, nxm…) |
| `src/core/` | Cœur métier : base de données, Battle.net, Minecraft, modding, collecte de métriques |

## Feuille de route

Voir [ROADMAP.md](ROADMAP.md) et les [issues](https://github.com/K0bus/Loom-Launcher/issues).

## Release

Un tag `v*` lance le workflow [Release](.github/workflows/release.yml) : build, paquets `.deb`,
`.rpm`, `.tar.gz` et `SHA256SUMS`, attachés à une release **en brouillon**. La version du tag doit
correspondre à celles de `native/Cargo.toml` et de `packaging/loom-launcher.spec`. Publier la release
reconstruit les dépôts APT/DNF et lance le build COPR.

## Licence

[GPL-3.0-only](LICENSE) — © 2026 K0bus.
