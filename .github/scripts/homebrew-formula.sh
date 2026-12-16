#!/usr/bin/env bash
# Print the Homebrew formula of a release, from its archives' .sha256 files.
#
#   homebrew-formula.sh <version> <directory with the .sha256 files> [base URL]
#
# The base URL defaults to the release's download URL on GitHub; a test passes
# a file:// URL to install archives it built itself. Fails when a file is
# missing or has no digest, so a partial release can't publish a formula that
# points at nothing. Copied from Xolotl's homebrew-formula.sh.
set -euo pipefail

version=${1:?version}
dir=${2:?directory}
base=${3:-https://github.com/wyrd-company/kynes/releases/download/$version}

[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || {
  echo "not a release version: $version" >&2
  exit 1
}

digest() {
  local file="$dir/kynes-$version-$1.tar.gz.sha256" value
  value=$(cut -d' ' -f1 "$file")
  if [[ ! $value =~ ^[0-9a-f]{64}$ ]]; then
    echo "no SHA-256 digest in $file" >&2
    return 1
  fi
  printf '%s' "$value"
}

mac_arm=$(digest aarch64-apple-darwin)
linux_arm=$(digest aarch64-unknown-linux-gnu)
linux_intel=$(digest x86_64-unknown-linux-gnu)

# The shape the tap's own check (brew test-bot --only-tap-syntax) accepts: the
# macOS archive at the top level, since on_macos may not hold a url, and no
# version line, since Homebrew reads it from the URL. Xolotl's script still
# writes the older shape, which that check refuses.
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
