# Fedora packaging (COPR)

Users install Loom Launcher on Fedora with:

```bash
sudo dnf copr enable k0bus/loom-launcher
sudo dnf install loom-launcher
```

The spec ([loom-launcher.spec](loom-launcher.spec)) repackages the prebuilt binary attached to the
GitHub release. Building from source on COPR would need network access (crates.io and the prebuilt
Skia binaries), which COPR blocks by default.

## One-time setup (needs your own accounts)

1. Create a Fedora account (FAS) and sign in on https://copr.fedorainfracloud.org/.
2. **New project** named `loom-launcher` (so the project is `k0bus/loom-launcher`; adjust `COPR_PROJECT`
   in `.github/workflows/copr.yml` if your COPR username differs). Select the chroots
   `fedora-rawhide-x86_64` and the current stable Fedora releases (x86_64 only).
3. Open https://copr.fedorainfracloud.org/api/ and copy the whole configuration block.
4. In GitHub: *Settings → Secrets and variables → Actions → New repository secret* named
   `COPR_CONFIG`, containing that block. The token expires after 180 days: renew it then.

## Releasing

Publishing a GitHub release triggers the `COPR` workflow, which builds a source RPM from the release
tarball and submits it to COPR. To rebuild a past release, run the workflow manually and give the tag.
