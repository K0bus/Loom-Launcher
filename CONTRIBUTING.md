# Contributing to Loom Launcher

Loom Launcher is a native Linux game launcher written in Rust with a [Slint](https://slint.dev) UI.
All code lives in the `native/` crate. Only native Slint calls are accepted: no webview, no Tauri.

## Module layout

### `native/ui/`

Slint UI: window, views, components and theme.

### `native/src/`

Application logic, wired to the Slint globals.

| File | Role |
|---|---|
| `main.rs` | Entry point, window setup, tray, wiring of every page |
| `library.rs` | Unified library model, persisted favorites, dispatch of actions to stores |
| `collections.rs` | Collections, per-game tags, hidden games and sort mode (pure model + JSON persistence in `native_collections.json`, tolerant of missing/corrupt files and vanished game ids) |
| `store.rs` | `Store` trait (scan, launch plan, running detection, install/uninstall/stop), `SteamStore`, `BattleNetStore` and the registry; add a store by implementing the trait |
| `gog.rs` | `GogStore`: GOG library from Heroic (Flatpak/native) and Minigalaxy, injectable roots for tests, start.sh or `heroic://launch/<id>` launch plans |
| `steam.rs` | Local Steam library scan, running game detection, launch, stop, install, uninstall |
| `battlenet.rs` | Mounts the Battle.net modules of `core/battlenet` |
| `detail.rs` | Game detail page: Steam metadata, news, achievements |
| `igdb.rs` | IGDB v4 client with on-disk cache |
| `images.rs` | Disk cache for covers and banners (Slint cannot load URLs) |
| `game_config.rs` | Per-game runner configuration (runner, GameMode, MangoHud, env vars) |
| `settings.rs` | Settings persisted under `~/.local/share/loom/` |
| `installer.rs` | Launcher install plans (pure planner, `pkexec` argv only, simulation only — `execute` refuses real runs) |
| `accounts.rs` | Steam, Battle.net and Microsoft account detection |
| `pages.rs` | Wiring of the Settings and Accounts pages |
| `studio.rs` | Modding Studio: Minecraft, World of Warcraft, Bethesda |
| `mcdata.rs` | Minecraft instance data: servers, ping, worlds, modpacks |
| `nxm.rs` | `nxm://` links (Nexus Mods), single instance, download and install |
| `mon.rs`, `monitoring.rs` | Monitoring page and metrics collector mounting |

### `native/src/core/`

Business core, independent of the UI.

| Path | Role |
|---|---|
| `db.rs` | SQLite database |
| `battlenet/` | Battle.net: `auth`, `detector`, `launcher`, `wow` |
| `minecraft/` | Instances, auth, manifests, runtime, modpacks, mods, launcher |
| `modding/` | Mod adapters (`bethesda`, `wow_adapter`), `fomod`, `conflicts`, `plugins`, `symlink`, `nexus`, `registry`, `providers/` |
| `monitoring/` | Metrics `collector` and `models` |

## Build and test

Requirements: stable Rust and the development libraries for fontconfig, freetype, xkbcommon,
wayland, X11, EGL/GL, OpenSSL and D-Bus.

```bash
cd native
cargo run --locked      # run the app
cargo test --locked     # unit and integration tests (what CI runs)
```

On NVIDIA/Wayland, prefix with `__NV_DISABLE_EXPLICIT_SYNC=1` if rendering is broken.

### Fixture mode (`LOOM_FIXTURE=1`)

`native/src/fixture.rs` provides a deterministic fictitious library (24 games across Steam,
Battle.net, Epic and GOG, with favorites, three collections, tags and two hidden games) so that
screenshots do not depend on the machine. It is enabled only when `LOOM_FIXTURE` is exactly `1`.
In this mode nothing is scanned or read from your real data: `HOME` and the XDG directories are
redirected to a temporary folder, and all network access is off (HTTP client without route, no
update check, IGDB, Steam name resolution, Blizzard/Microsoft accounts or nxm:// registration).
The CI `ui-smoke` job uses it, together with `LOOM_START_PAGE`, `LOOM_START_FILTER` (9 = first
collection), `LOOM_SIZE` and `LOOM_SNAPSHOT`.

### UI smoke test (headless)

`native/src/ui_smoke.rs` instantiates the Slint `AppWindow` with the `i-slint-backend-testing`
backend: no display server, no window, no network. It runs as part of `cargo test`, or alone with:

```bash
cd native
cargo test --locked ui_smoke
```

It checks that the UI builds, that every page (0-4) can be selected and shown, and that the model
and filter properties round-trip. Pixel snapshots are not available in the testing backend; CI has a
best-effort `ui-smoke` job that runs the real binary under `xvfb-run` and uploads a screenshot.

## Dry-run workflow

Contributors are often playing while they work, so **tests and audits must never launch a game**.

- Tests must not call the real launch, stop, install or uninstall paths. Test the command that
  would be built, not its execution.
- To inspect what the launcher would do without side effects, use the dry-run audit:

  ```bash
  LOOM_DRY_RUN=1 loom-native --audit
  ```

  With `LOOM_DRY_RUN=1` the launch commands are resolved and reported but never spawned.
  The audit also prints a `Launchers` section (detected Steam / Battle.net / Epic / GOG and
  performance hints). Detection lives in `native/src/launchers.rs`: pure functions over an injectable
  `Env` (home, PATH dirs), tested against temp-dir fixtures; it never installs or runs anything.
  The Epic store (`native/src/epic.rs`) reads Heroic/Legendary config read-only via injectable roots
  (same fixture-based tests); install/uninstall only open Heroic, never run silently.

## Commits

We use [Conventional Commits](https://www.conventionalcommits.org): `feat:`, `fix:`, `ci:`,
`chore:`, `docs:`, `refactor:`, `test:`, with an optional scope, for example
`fix(battlenet): launch games with launch codes`. Use `!` or a `BREAKING CHANGE:` footer for
breaking changes.

Commits feed [git-cliff](https://git-cliff.org) (`cliff.toml`, English, and `cliff.fr.toml`,
French) to generate the changelog and release notes: **English first, French second**. Keep the
subject line short and meaningful, since it appears verbatim in the changelog.

## Releases

1. Bump the version in **both** `native/Cargo.toml` and `packaging/loom-launcher.spec`. They must
   match.
2. Commit (`chore(release): bump version to X.Y.Z`) and push to `main`.
3. Tag and push: `git tag vX.Y.Z && git push origin vX.Y.Z`. The tag must match
   `native/Cargo.toml`, otherwise the workflow fails.
4. The [Release](.github/workflows/release.yml) workflow builds the binary and the `.deb`, `.rpm`,
   `.tar.gz` packages with `SHA256SUMS`, and creates a **draft** GitHub release with the bilingual
   notes.
5. Review the draft and **publish** it. Publishing triggers the downstream workflows: the
   [COPR](.github/workflows/copr.yml) workflow (Fedora, see [packaging/COPR.md](packaging/COPR.md))
   and the [package repositories workflow](.github/workflows/repos.yml) (APT/DNF repos).
