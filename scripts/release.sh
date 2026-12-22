#!/usr/bin/env bash
# Tags a release and pushes it; GitHub Actions does the rest. Usage: scripts/release.sh <version>
set -euo pipefail

version="${1:?usage: $0 <version>}"
version="${version#v}"
tag="v${version}"
die() { echo "release: $*" >&2; exit 1; }

cd "$(dirname "$0")/.."
[ -z "$(git status --porcelain)" ] || die "the working tree is not clean"
[ "$(git branch --show-current)" = main ] || die "not on main"
git fetch --quiet --tags origin main
git merge-base --is-ancestor origin/main HEAD || die "main is behind origin/main"
! git rev-parse -q --verify "refs/tags/$tag" >/dev/null || die "tag $tag already exists"

perl -pi -e "s/^version = \".*\"/version = \"${version}\"/" Cargo.toml
# Only refreshes jray's own entry in Cargo.lock; dependencies stay as tested.
cargo update --quiet --package jray
cargo test --quiet --locked
if ! git diff --quiet; then
  git commit --quiet -m "chore(release): $tag" Cargo.toml Cargo.lock
fi
git tag "$tag"
git push --atomic origin main "$tag"
echo "Pushed $tag: https://github.com/pisand/jray/actions"
