#!/usr/bin/env bash
# Prints the Homebrew formula for a release. Usage: homebrew-formula.sh <version> <dir with the archives>
set -euo pipefail

version="${1:?usage: $0 <version> <dist dir>}"
dist="${2:?usage: $0 <version> <dist dir>}"

# Prints the url and sha256 lines for one target.
asset() {
  local file="jray-v${version}-$1.tar.xz" sum
  if command -v sha256sum >/dev/null; then
    sum="$(sha256sum "$dist/$file")" || return 1
  else
    sum="$(shasum -a 256 "$dist/$file")" || return 1
  fi
  printf '      url "https://github.com/pisand/jray/releases/download/v%s/%s"\n' "$version" "$file"
  printf '      sha256 "%s"' "${sum%% *}"
}

# Assigned first so that a missing archive stops the script.
mac_arm="$(asset aarch64-apple-darwin)"
mac_intel="$(asset x86_64-apple-darwin)"
linux_arm="$(asset aarch64-unknown-linux-musl)"
linux_intel="$(asset x86_64-unknown-linux-musl)"

cat <<FORMULA
class Jray < Formula
  desc "Read-only Jira Cloud CLI for people and AI agents"
  homepage "https://github.com/pisand/jray"
  version "${version}"
  license "MIT"

  on_macos do
    on_arm do
${mac_arm}
    end
    on_intel do
${mac_intel}
    end
  end

  on_linux do
    on_arm do
${linux_arm}
    end
    on_intel do
${linux_intel}
    end
  end

  def install
    bin.install "jray"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/jray --version")
  end
end
FORMULA
