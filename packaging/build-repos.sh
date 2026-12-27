#!/usr/bin/env bash
# Builds signed APT and RPM repositories (static files, served by GitHub Pages).
# Usage: packaging/build-repos.sh <site_dir> <packages_dir>
#   <site_dir>      checkout of the gh-pages branch (previous versions are kept)
#   <packages_dir>  directory holding the new *.deb and *.rpm
# Env: GPG_KEY_ID (optional) - when set, repositories are signed with that key (already imported).
# Needs: dpkg-dev (dpkg-scanpackages), apt-utils (apt-ftparchive), createrepo-c, gnupg, gzip.
set -euo pipefail
site="${1:?site dir}"; pkgs="${2:?packages dir}"
base_url="${REPO_BASE_URL:-https://k0bus.github.io/Loom-Launcher}"
key="${GPG_KEY_ID:-}"
sign=()
if [ -n "$key" ]; then
  sign=(--batch --yes --pinentry-mode loopback --local-user "$key")
  [ -n "${GPG_PASSPHRASE:-}" ] && sign+=(--passphrase "$GPG_PASSPHRASE")
fi

# ---- APT ----
apt="$site/apt"
mkdir -p "$apt/pool/main" "$apt/dists/stable/main/binary-amd64"
cp -f "$pkgs"/*.deb "$apt/pool/main/" 2>/dev/null || true
if ls "$apt"/pool/main/*.deb >/dev/null 2>&1; then
  ( cd "$apt" && dpkg-scanpackages --multiversion pool/main > dists/stable/main/binary-amd64/Packages )
  gzip -9kf "$apt/dists/stable/main/binary-amd64/Packages"
  ( cd "$apt/dists/stable" && apt-ftparchive \
      -o APT::FTPArchive::Release::Origin="Loom Launcher" \
      -o APT::FTPArchive::Release::Label="Loom Launcher" \
      -o APT::FTPArchive::Release::Suite="stable" \
      -o APT::FTPArchive::Release::Codename="stable" \
      -o APT::FTPArchive::Release::Architectures="amd64" \
      -o APT::FTPArchive::Release::Components="main" release . > Release )
  if [ -n "$key" ]; then
    gpg "${sign[@]}" --armor --detach-sign -o "$apt/dists/stable/Release.gpg" "$apt/dists/stable/Release"
    gpg "${sign[@]}" --clearsign -o "$apt/dists/stable/InRelease" "$apt/dists/stable/Release"
    gpg --batch --yes --armor --export "$key" > "$site/key.asc"
    gpg --batch --yes --export "$key" > "$site/loom-launcher.gpg"
  fi
fi

# ---- RPM ----
rpm="$site/rpm"
mkdir -p "$rpm/x86_64"
cp -f "$pkgs"/*.rpm "$rpm/x86_64/" 2>/dev/null || true
if ls "$rpm"/x86_64/*.rpm >/dev/null 2>&1; then
  createrepo_c --update "$rpm/x86_64"
  if [ -n "$key" ]; then
    gpg "${sign[@]}" --armor --detach-sign -o "$rpm/x86_64/repodata/repomd.xml.asc" "$rpm/x86_64/repodata/repomd.xml"
  fi
fi

# ---- Client configuration files ----
if [ -n "$key" ]; then
  apt_opts="[signed-by=/usr/share/keyrings/loom-launcher.gpg]"; repo_gpgcheck=1
else
  apt_opts="[trusted=yes]"; repo_gpgcheck=0
fi
echo "deb $apt_opts $base_url/apt stable main" > "$site/loom-launcher.list"
cat > "$site/loom-launcher.repo" <<R
[loom-launcher]
name=Loom Launcher
baseurl=$base_url/rpm/x86_64
enabled=1
gpgcheck=0
repo_gpgcheck=$repo_gpgcheck
gpgkey=$base_url/key.asc
R
# (gpgcheck=0: the RPM files themselves are not signed; repository metadata is.)
cat > "$site/index.html" <<H
<!doctype html><meta charset="utf-8"><title>Loom Launcher packages</title>
<h1>Loom Launcher — package repositories</h1>
<p>See the <a href="https://github.com/K0bus/Loom-Launcher#installation">installation instructions</a>.</p>
H
touch "$site/.nojekyll"
echo "repositories ready in $site"
