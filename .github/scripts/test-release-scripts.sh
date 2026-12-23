#!/usr/bin/env bash
# Tests the release scripts and release-chain configuration without publishing
# anything: homebrew-formula.sh renders a formula from SHA256SUMS that passes
# `brew style` and `brew audit` (or Ruby's syntax check where Homebrew is not
# installed), refuses missing, duplicated or malformed checksum entries, and
# the intentional-release hook check passes cleanly when yq is installed.
# `task test:release` runs it, and CI runs it on every pull request.
set -euo pipefail

scripts=$(cd "$(dirname "$0")" && pwd)
repo_root=$(cd "$scripts/../.." && pwd)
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
: >"$sums/SHA256SUMS"
for target in "${targets[@]}"; do
  digest=$(printf '%s' "$target" | sha256sum | cut -d' ' -f1)
  printf '%s  kynes-1.2.3-%s.tar.gz\n' "$digest" "$target" >>"$sums/SHA256SUMS"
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

# A custom base URL, as the homebrew-formula action passes with the release tag.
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

empty_dir="$scratch/empty"
mkdir "$empty_dir"
expect_fail "refuses missing SHA256SUMS" "missing checksum manifest" "$scripts/homebrew-formula.sh" 1.2.3 "$empty_dir"

partial="$scratch/partial"
mkdir "$partial"
grep -v 'aarch64-apple-darwin' "$sums/SHA256SUMS" >"$partial/SHA256SUMS"
expect_fail "refuses a missing archive entry" "missing SHA-256 digest" "$scripts/homebrew-formula.sh" 1.2.3 "$partial"

duplicate="$scratch/duplicate"
mkdir "$duplicate"
cat "$sums/SHA256SUMS" "$sums/SHA256SUMS" >"$duplicate/SHA256SUMS"
expect_fail "refuses duplicate archive entries" "duplicate SHA-256 digest" "$scripts/homebrew-formula.sh" 1.2.3 "$duplicate"

malformed="$scratch/malformed"
mkdir "$malformed"
sed 's/^[0-9a-f]\{64\}/not-a-digest/' "$sums/SHA256SUMS" >"$malformed/SHA256SUMS"
expect_fail "refuses a malformed digest" "invalid checksum line" "$scripts/homebrew-formula.sh" 1.2.3 "$malformed"

extra_field="$scratch/extra-field"
mkdir "$extra_field"
sed '1s/  / invalid  /' "$sums/SHA256SUMS" >"$extra_field/SHA256SUMS"
expect_fail "refuses a checksum line with extra fields" "invalid checksum line" "$scripts/homebrew-formula.sh" 1.2.3 "$extra_field"

expect_fail "refuses a version that is not X.Y.Z" "not a release version" "$scripts/homebrew-formula.sh" v1.2.3 "$sums"

## intentional-release hooks & action layout

for action in build-release smoke-release homebrew-formula build-image smoke-image; do
  check "composite action $action exists" test -f "$repo_root/.github/actions/$action/action.yml"
done

if command -v yq >/dev/null && command -v jq >/dev/null; then
  if hooks_out="$(bash "$repo_root/.github/actions/intentional-release/cut/hooks.sh" "$repo_root" direct release.yml 2>&1)"; then
    if [[ "$hooks_out" == *"::warning"* ]]; then
      fail "release hook check produced warnings: $hooks_out"
    else
      pass "intentional-release hooks check"
    fi
  else
    fail "intentional-release hooks check: $hooks_out"
  fi
else
  echo "note: skipping intentional-release hooks check (yq or jq not installed)"
fi

if ((failures > 0)); then
  echo "$failures release script checks failed" >&2
  exit 1
fi
echo "all release script checks passed"
