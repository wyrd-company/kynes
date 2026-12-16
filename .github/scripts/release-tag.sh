#!/usr/bin/env bash
# Decides whether RELEASE_TAG is a release of the kynes release unit: an
# Intentional release record whose applied release is in the working tree.
# Writes release=true|false to GITHUB_OUTPUT when set, and to stdout.
#
#   release=true   a record with baseline: false; release.yml releases it.
#   release=false  a baseline record; nothing to release.
#   exit 1         any other tag; release.yml refuses it.
#
# The annotated tag object must be in the local repository: a checkout of a
# tag ref does not reliably fetch it. Copied from Xolotl's release-tag.sh,
# with a check of Cargo.lock added, since `intentional apply` does not write it.
set -euo pipefail

tag=${RELEASE_TAG:?}

refuse() {
  echo "::error::refusing to release ${tag}: $1" >&2
  exit 1
}

decide() {
  if [ -n "${GITHUB_OUTPUT:-}" ]; then echo "release=$1" >>"$GITHUB_OUTPUT"; fi
  echo "release=$1"
}

[[ "$(git cat-file -t "refs/tags/${tag}" 2>/dev/null)" == "tag" ]] || refuse "not an annotated tag"
body="$(git cat-file -p "refs/tags/${tag}" | sed '1,/^$/d')"
[[ "$(printf '%s\n' "$body" | head -n1)" == "intentional release record" ]] || refuse "not an Intentional release record"
field() { printf '%s\n' "$body" | sed -n "s/^$1: //p" | head -n1; }

[[ "$(field tag-id)" == "release-unit/kynes/primary" ]] || refuse "unexpected tag-id $(field tag-id)"
[[ "$(field version)" == "$tag" ]] || refuse "record version $(field version) does not match the tag"
case "$(field baseline)" in
  true)
    echo "::notice::${tag} is a baseline record; nothing to release."
    decide false
    exit 0
    ;;
  false) ;;
  *) refuse "record has no baseline field" ;;
esac
[[ -n "$(field plan-digest)" ]] || refuse "record has no plan digest"

# The tagged commit must carry the applied release.
version="$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)"
[[ "$version" == "$tag" ]] || refuse "Cargo.toml version $version is not $tag (was intentional apply committed?)"
locked="$(awk '$0 == "name = \"kynes\"" { getline; print; exit }' Cargo.lock | cut -d'"' -f2)"
[[ "$locked" == "$tag" ]] || refuse "Cargo.lock has kynes $locked, not $tag (run cargo update -w --offline after intentional apply)"
grep -q "^## ${tag}\$" CHANGELOG.md || refuse "CHANGELOG.md has no ${tag} section"
decide true
