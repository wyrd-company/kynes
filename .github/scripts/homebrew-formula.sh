#!/usr/bin/env bash
# Print the Homebrew formula of a release, from the SHA256SUMS file that the
# release chain's collect.sh writes alongside the release archives.
#
#   homebrew-formula.sh <version> <directory with SHA256SUMS> [base URL]
#
# The base URL defaults to the release's download URL on GitHub; a test passes
# a custom base URL when needed. Fails when SHA256SUMS or any archive entry is
# missing, duplicated or malformed, so a partial release cannot publish a
# formula that points at nothing.
set -euo pipefail

version=${1:?version}
dir=${2:?directory}
base=${3:-https://github.com/wyrd-company/kynes/releases/download/$version}

[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || {
  echo "not a release version: $version" >&2
  exit 1
}

sums="$dir/SHA256SUMS"
if [[ ! -f "$sums" ]]; then
  echo "missing checksum manifest: $sums" >&2
  exit 1
fi

digest() {
  local archive="kynes-$version-$1.tar.gz"
  local matches=() line value
  while IFS= read -r line; do
    if [[ "$line" == *"  "* && "${line#*  }" == "$archive" ]] || [[ "$line" == *" *"* && "${line#* \*}" == "$archive" ]]; then
      matches+=("$line")
    fi
  done <"$sums"
  if [[ ${#matches[@]} -eq 0 ]]; then
    echo "missing SHA-256 digest for $archive in $sums" >&2
    return 1
  fi
  if [[ ${#matches[@]} -gt 1 ]]; then
    echo "duplicate SHA-256 digest for $archive in $sums" >&2
    return 1
  fi
  value="${matches[0]%% *}"
  if [[ ! $value =~ ^[0-9a-f]{64}$ ]]; then
    echo "no SHA-256 digest for $archive in $sums" >&2
    return 1
  fi
  printf '%s' "$value"
}

mac_arm=$(digest aarch64-apple-darwin)
linux_arm=$(digest aarch64-unknown-linux-gnu)
linux_intel=$(digest x86_64-unknown-linux-gnu)

# The shape the tap's own check (brew test-bot --only-tap-syntax) accepts: the
# macOS archive at the top level, since on_macos may not hold a url, and no
# version line, since Homebrew reads it from the URL.
cat <<FORMULA
class Kynes < Formula
  desc "Signed authority that operators grant to agents, who verify and delegate it"
  homepage "https://github.com/wyrd-company/kynes"
  url "$base/kynes-$version-aarch64-apple-darwin.tar.gz"
  sha256 "$mac_arm"
  license "Apache-2.0"

  on_macos do
    depends_on arch: :arm
  end

  on_linux do
    on_arm do
      url "$base/kynes-$version-aarch64-unknown-linux-gnu.tar.gz"
      sha256 "$linux_arm"
    end

    on_intel do
      url "$base/kynes-$version-x86_64-unknown-linux-gnu.tar.gz"
      sha256 "$linux_intel"
    end
  end

  def install
    bin.install "kynes"
    prefix.install_metafiles
  end

  test do
    assert_match "kynes #{version}", shell_output("#{bin}/kynes --version")
    assert_match "name: kynes", shell_output("#{bin}/kynes skill")
  end
end
FORMULA
