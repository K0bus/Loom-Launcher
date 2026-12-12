#!/usr/bin/env bash
# Generates bilingual release notes and changelogs (English first, French second).
# Usage: packaging/release-notes.sh <tag> <outdir>
# Writes <outdir>/CHANGELOG.md (en), <outdir>/CHANGELOG.fr.md (fr) and ./RELEASE_NOTES.md.
# Requires git-cliff and a full git history (tags included).
set -euo pipefail
tag="${1:?tag}"; out="${2:?outdir}"
repo="${GITHUB_REPOSITORY:-K0bus/Loom-Launcher}"
mkdir -p "$out"

# Full changelogs (whole history), one per language
git-cliff --config cliff.toml    --tag "$tag" -o "$out/CHANGELOG.md"    >/dev/null 2>&1
git-cliff --config cliff.fr.toml --tag "$tag" -o "$out/CHANGELOG.fr.md" >/dev/null 2>&1

# Changes of this release only (since the previous tag); drop the "## [version]" line
latest() { git-cliff --config "$1" --latest --tag "$tag" --strip all 2>/dev/null | sed '/^## \[/d'; }
prev="$(git describe --tags --abbrev=0 --match 'v[0-9]*' "${tag}^" 2>/dev/null || true)"
compare=""
[ -n "$prev" ] && compare="https://github.com/${repo}/compare/${prev}...${tag}"

{
  latest cliff.toml
  echo "## Downloads"
  echo "- \`.deb\` (Debian/Ubuntu), \`.rpm\` (Fedora/openSUSE)"
  echo "- \`.AppImage\` (any distribution): \`chmod +x\`, then run"
  echo "- \`.tar.gz\` (portable, with \`.desktop\` and icon) and raw \`linux-x86_64\` binary"
  echo "- Source code: the \`Source code\` archives below"
  echo "- \`SHA256SUMS\`: checksums of every attached file"
  echo "- \`CHANGELOG.md\` (English) and \`CHANGELOG.fr.md\` (French): full history"
  [ -n "$compare" ] && printf '\n**Full changelog**: %s\n' "$compare"
  printf '\n---\n\n## 🇫🇷 Français\n\n'
  latest cliff.fr.toml
  echo "## Téléchargements"
  echo "- \`.deb\` (Debian/Ubuntu), \`.rpm\` (Fedora/openSUSE)"
  echo "- \`.AppImage\` (toutes distributions) : \`chmod +x\` puis lancer"
  echo "- \`.tar.gz\` (portable, avec \`.desktop\` et icône) et binaire brut \`linux-x86_64\`"
  echo "- Code source : les archives \`Source code\` ci-dessous"
  echo "- \`SHA256SUMS\` : sommes de contrôle de tous les fichiers"
  echo "- \`CHANGELOG.md\` (anglais) et \`CHANGELOG.fr.md\` (français) : historique complet"
  [ -n "$compare" ] && printf '\n**Changelog complet** : %s\n' "$compare"
} > RELEASE_NOTES.md
