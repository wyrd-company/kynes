#!/usr/bin/env bash
# Tests the release scripts without publishing anything: homebrew-formula.sh
# renders a formula from sample checksums that passes `brew style` (or Ruby's
# syntax check where Homebrew is not installed), and release-tag.sh accepts a
# release record, skips a baseline and refuses every other tag, in a scratch
# repository. `task test:release` runs it, and CI runs it on every pull request.
set -euo pipefail

scripts=$(cd "$(dirname "$0")" && pwd)
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
failures=0

pass() { echo "ok: $1"; }
fail() {
  echo "FAILED: $1" >&2
  failures=$((failures + 1))
}

# check <name> <command...>: the command must succeed.
check() {
  local name=$1
  shift
  if "$@"; then pass "$name"; else fail "$name"; fi
}

# expect_fail <name> <reason> <command...>: the command must exit non-zero
# and say <reason>, so a check cannot pass by failing for another reason.
expect_fail() {
  local name=$1 reason=$2
  shift 2
  if "$@" >"$scratch/out" 2>&1; then
    fail "$name: expected a failure, got: $(cat "$scratch/out")"
  elif grep -qF -- "$reason" "$scratch/out"; then
    pass "$name"
  else
    fail "$name: failed without saying '$reason': $(cat "$scratch/out")"
  fi
}

## homebrew-formula.sh

sums="$scratch/sums"
mkdir "$sums"
targets=(aarch64-apple-darwin aarch64-unknown-linux-gnu x86_64-unknown-linux-gnu)
for target in "${targets[@]}"; do
  digest=$(printf '%s' "$target" | sha256sum | cut -d' ' -f1)
  printf '%s  kynes-1.2.3-%s.tar.gz\n' "$digest" "$target" >"$sums/kynes-1.2.3-$target.tar.gz.sha256"
done

formula="$scratch/kynes.rb"
if "$scripts/homebrew-formula.sh" 1.2.3 "$sums" >"$formula"; then pass "renders a formula"; else fail "renders a formula"; fi
for target in "${targets[@]}"; do
  digest=$(printf '%s' "$target" | sha256sum | cut -d' ' -f1)
  url="https://github.com/wyrd-company/kynes/releases/download/1.2.3/kynes-1.2.3-$target.tar.gz"
  # Each url line is followed by the sha256 of the same archive.
  if grep -A1 -F "url \"$url\"" "$formula" | grep -qF "sha256 \"$digest\""; then pass "$target: URL and digest"; else fail "$target: URL and digest"; fi
done
# Homebrew reads the version from the URL; a version line fails the tap's audit.
if grep -q '^  version ' "$formula"; then fail "no version line"; else pass "no version line"; fi
check "class name" grep -qF 'class Kynes < Formula' "$formula"
check "installs kynes" grep -qF 'bin.install "kynes"' "$formula"

# A file:// base URL, as the pull request's install test uses.
"$scripts/homebrew-formula.sh" 1.2.3 "$sums" file:///dist >"$scratch/local.rb"
check "base URL" grep -qF 'url "file:///dist/kynes-1.2.3-x86_64-unknown-linux-gnu.tar.gz"' "$scratch/local.rb"

if command -v brew >/dev/null; then
  # The checks the tap runs on itself (brew test-bot --only-tap-syntax), in a
  # throwaway tap: brew style and brew audit refuse a formula outside a tap.
  # brew trust writes to XDG_CONFIG_HOME, so point it at the scratch directory.
  tap=kynes-release-test/check
  export XDG_CONFIG_HOME="$scratch/config" HOMEBREW_NO_AUTO_UPDATE=1 HOMEBREW_NO_INSTALL_CLEANUP=1 HOMEBREW_NO_ENV_HINTS=1
  if brew tap-new --no-git "$tap" >"$scratch/out" 2>&1; then
    trap 'brew untap --force "$tap" >/dev/null 2>&1 || true; rm -rf "$scratch"' EXIT
    cp "$formula" "$(brew --repository "$tap")/Formula/kynes.rb"
    brew trust --tap "$tap" >/dev/null 2>&1 || true
    if brew style --formula "$tap/kynes"; then pass "brew style"; else fail "brew style"; fi
    if brew audit --formula "$tap/kynes"; then pass "brew audit"; else fail "brew audit"; fi
  else
    fail "brew tap-new: $(cat "$scratch/out")"
  fi
elif command -v ruby >/dev/null; then
  if ruby -c "$formula"; then pass "ruby -c (Homebrew is not installed)"; else fail "ruby -c"; fi
else
  fail "neither brew nor ruby is installed, so the formula's syntax is unchecked"
fi

partial="$scratch/partial"
cp -r "$sums" "$partial"
rm "$partial/kynes-1.2.3-aarch64-apple-darwin.tar.gz.sha256"
expect_fail "refuses a missing archive digest" "No such file" "$scripts/homebrew-formula.sh" 1.2.3 "$partial"
echo "not-a-digest  kynes-1.2.3-aarch64-apple-darwin.tar.gz" >"$partial/kynes-1.2.3-aarch64-apple-darwin.tar.gz.sha256"
expect_fail "refuses a malformed digest" "no SHA-256 digest" "$scripts/homebrew-formula.sh" 1.2.3 "$partial"
expect_fail "refuses a version that is not X.Y.Z" "not a release version" "$scripts/homebrew-formula.sh" v1.2.3 "$sums"

## release-tag.sh

repo="$scratch/repo"
git init -q "$repo"
cd "$repo"
git config user.name test
git config user.email test@example.com
git config tag.gpgSign false
git config commit.gpgSign false

# commit <Cargo.toml version> <Cargo.lock version> <CHANGELOG heading>
commit() {
  printf '[package]\nname = "kynes"\nversion = "%s"\n' "$1" >Cargo.toml
  printf '[[package]]\nname = "kynes"\nversion = "%s"\n' "$2" >Cargo.lock
  printf '# Changelog\n\n## %s\n\n- A change.\n' "$3" >CHANGELOG.md
  git add Cargo.toml Cargo.lock CHANGELOG.md
  git commit -q --allow-empty -m "release $1"
}

# record <tag> <tag-id> <version> <baseline> [plan digest]: an annotated tag with an Intentional release record.
record() {
  git tag -a "$1" -F - <<RECORD
intentional release record

contract: contract-2
generator: intentional 0.5.1
plan-digest: ${5-sha256:0000000000000000000000000000000000000000000000000000000000000000}
tag-id: $2
version: $3
baseline: $4
RECORD
}

decides() {
  local name=$1 tag=$2 expected=$3 got
  if got=$(RELEASE_TAG=$tag GITHUB_OUTPUT='' "$scripts/release-tag.sh" 2>"$scratch/err" | tail -n1); then
    if [[ "$got" == "release=$expected" ]]; then pass "$name"; else fail "$name: got $got"; fi
  else
    fail "$name: refused: $(cat "$scratch/err")"
  fi
}

refuses() {
  local name=$1 tag=$2 reason=$3
  expect_fail "$name" "$reason" env RELEASE_TAG="$tag" GITHUB_OUTPUT='' "$scripts/release-tag.sh"
}

commit 0.0.0 0.0.0 0.0.0
record 0.0.0 release-unit/kynes/primary 0.0.0 true ""
decides "skips a baseline record" 0.0.0 false

commit 1.2.3 1.2.3 1.2.3
record 1.2.3 release-unit/kynes/primary 1.2.3 false
decides "releases a release record" 1.2.3 true
output="$scratch/github-output"
RELEASE_TAG=1.2.3 GITHUB_OUTPUT=$output "$scripts/release-tag.sh" >/dev/null
check "writes GITHUB_OUTPUT" grep -qx "release=true" "$output"

git tag 1.2.4
refuses "refuses a lightweight tag" 1.2.4 "not an annotated tag"
git tag -a 1.2.5 -m "1.2.5"
refuses "refuses an annotated tag that is not a record" 1.2.5 "not an Intentional release record"
record 1.2.6 release-unit/kynes-docs/primary 1.2.6 false
refuses "refuses another release unit's record" 1.2.6 "unexpected tag-id"
record 1.2.7 release-unit/kynes/primary 1.2.3 false
refuses "refuses a record of another version" 1.2.7 "does not match the tag"
record 1.2.8 release-unit/kynes/primary 1.2.8 false ""
refuses "refuses a record with no plan digest" 1.2.8 "no plan digest"
git tag -a 1.2.9 -F - <<'RECORD'
intentional release record

plan-digest: sha256:0000000000000000000000000000000000000000000000000000000000000000
tag-id: release-unit/kynes/primary
version: 1.2.9
RECORD
refuses "refuses a record with no baseline field" 1.2.9 "no baseline field"
refuses "refuses a tag that does not exist" 9.9.9 "not an annotated tag"

commit 2.0.0 1.2.3 2.0.0
record 2.0.0 release-unit/kynes/primary 2.0.0 false
refuses "refuses a commit whose Cargo.lock was not updated" 2.0.0 "Cargo.lock has kynes 1.2.3"
commit 2.0.1 2.0.1 2.0.0
record 2.0.1 release-unit/kynes/primary 2.0.1 false
refuses "refuses a commit whose CHANGELOG.md has no section for the tag" 2.0.1 "CHANGELOG.md has no 2.0.1 section"
commit 2.0.1 2.0.1 2.0.1
record 2.0.2 release-unit/kynes/primary 2.0.2 false
refuses "refuses a commit whose Cargo.toml has another version" 2.0.2 "Cargo.toml version 2.0.1 is not 2.0.2"

if ((failures > 0)); then
  echo "$failures release script checks failed" >&2
  exit 1
fi
echo "all release script checks passed"
