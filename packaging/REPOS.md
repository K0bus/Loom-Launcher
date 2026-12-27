# APT / DNF repositories (automatic updates)

Every published GitHub release triggers `.github/workflows/repos.yml`, which rebuilds two static
repositories on GitHub Pages (`gh-pages` branch):

- APT: `https://k0bus.github.io/Loom-Launcher/apt` (suite `stable`, component `main`, `amd64`)
- RPM: `https://k0bus.github.io/Loom-Launcher/rpm/x86_64`

Once added, `apt upgrade` / `dnf upgrade` bring new versions; the in-app update check tells the user
the exact command when a newer release exists.

## One-time setup (maintainer)

1. **Enable Pages**: *Settings → Pages → Source: Deploy from a branch → `gh-pages` / root*
   (the branch is created by the first run of the workflow).
2. **Signing key** (recommended):
   ```bash
   gpg --quick-generate-key "Loom Launcher <you@example.org>" rsa4096 sign 5y
   gpg --armor --export-secret-keys <KEYID>   # → secret REPO_GPG_PRIVATE_KEY (no passphrase, or add REPO_GPG_PASSPHRASE)
   ```
   Without the secret the repositories are published unsigned (`trusted=yes` / `gpgcheck=0`).
3. Run the workflow once from the *Actions* tab (`Package repositories`, give a tag such as `v0.1.2`).

## Fedora / Nobara (alternative to COPR)

```bash
sudo curl -fsSL -o /etc/yum.repos.d/loom-launcher.repo https://k0bus.github.io/Loom-Launcher/loom-launcher.repo
sudo dnf install loom-launcher
```

## Debian / Ubuntu

```bash
curl -fsSL https://k0bus.github.io/Loom-Launcher/loom-launcher.gpg | sudo tee /usr/share/keyrings/loom-launcher.gpg >/dev/null
sudo curl -fsSL -o /etc/apt/sources.list.d/loom-launcher.list https://k0bus.github.io/Loom-Launcher/loom-launcher.list
sudo apt update && sudo apt install loom-launcher
```

## Unattended updates

- Fedora: `sudo dnf install dnf5-plugin-automatic` (or `dnf-automatic`) and enable the timer.
- Debian/Ubuntu: `unattended-upgrades` with the `Loom Launcher` origin allowed.
