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

**Fedora** (dépôt COPR, mises à jour via DNF) :

```bash
sudo dnf copr enable k0bus/loom-launcher
sudo dnf install loom-launcher
```

**Autres distributions** : téléchargez le fichier depuis les
[releases](https://github.com/K0bus/Loom-Launcher/releases) : `.deb` (Debian/Ubuntu), `.rpm`,
`.AppImage` (toutes distributions), archive `.tar.gz` portable ou binaire brut.

## Développement

Prérequis : Rust stable et les bibliothèques de développement (fontconfig, freetype, xkbcommon,
wayland, X11, EGL/GL, OpenSSL, D-Bus).

```bash
cd native
cargo run --locked      # lancer l'application
cargo test --locked     # tests
```

Sur NVIDIA/Wayland, préfixer avec `__NV_DISABLE_EXPLICIT_SYNC=1` si l'affichage pose problème.

Organisation de `native/` :

| Chemin | Rôle |
|---|---|
| `ui/` | Interface Slint (fenêtre, vues, composants, thème) |
| `src/` | Logique de l'application (pages, paramètres, Steam, IGDB, monitoring, nxm…) |
| `src/core/` | Cœur métier : base de données, Battle.net, Minecraft, modding, collecte de métriques |

## Release

Un tag `v*` lance le workflow [Release](.github/workflows/release.yml) : build, paquets `.deb`,
`.rpm`, `.tar.gz` et `SHA256SUMS`, attachés à une release **en brouillon**. La version du tag doit
correspondre à celle de `native/Cargo.toml`.

## Licence

[GPL-3.0-only](LICENSE) — © 2026 K0bus.
