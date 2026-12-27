# Roadmap

Issues and their grouping live in the [GitHub issues](https://github.com/K0bus/Loom-Launcher/issues)
(milestones = target releases). This file is the high-level view.

## 0.2 — Quality & distribution
- Automatic updates: APT/DNF repositories on GitHub Pages, in-app update check (SHA-256 verified self-update for AppImage / portable)
- Reliable library: every title resolved to its real name (Steam store lookup, non-games filtered), consistent cross-platform matching
- Safe launch diagnostics: `LOOM_DRY_RUN=1 loom-launcher --audit` shows what would run without starting anything
- CI hardening: clippy (blocking), conventional-commit check, packaging lint, scheduled `cargo audit`, Dependabot

## 0.3 — More stores
- ~~Epic Games Store (Legendary / Heroic config import)~~ (done: `native/src/epic.rs`, issue #10; launches via `legendary` or Heroic); ~~GOG library via Heroic and Minigalaxy~~ (done: `native/src/gog.rs`, issue #11; install/uninstall hand over to Heroic)
- ~~Unified library model: one `Store` trait (scan, launch plan, running detection) instead of per-store branches in `library.rs`~~ (done: `native/src/store.rs`)
- Launcher detection (read-only): Steam, Battle.net, Epic, GOG status + performance hints in `--audit` and Settings (`native/src/launchers.rs`, issue #29 step 1); install plans (polkit `pkexec`, simulation only, no real execution yet): `loom-native --plan-install <steam|battlenet|epic|gog|all>` and the Settings "Simuler l'installation" button (`native/src/installer.rs`, issue #29 step 2)
- Cross-store duplicate detection (same game owned on Steam and GOG)

## 0.4 — Library experience
- ~~Collections, tags, hidden games, custom sort~~ (done: `native/src/collections.rs`, issue #13; collection chips, hide/unhide, tags and collection editing in the game page, sort cycle button)
- Playtime and last-played history across stores
- Controller-friendly / fullscreen mode

## Later
- Flatpak packaging (Flathub)
- Cloud-save sync (Steam Cloud, Ludusavi)
- Per-game Proton/Wine version management
- Plugin system for community store adapters
- Windows-on-Linux prefix health checks (Battle.net, Epic)

## Principles
- Native Slint UI only (no web view)
- Never launch anything from tests: launchers expose a dry-run plan
- Conventional Commits; changelog is generated, English first then French
