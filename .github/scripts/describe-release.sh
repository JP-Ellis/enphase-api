#!/usr/bin/env bash
# Describes the release that `release-plz update` left in the working tree.
#
# Usage: describe-release.sh <crate> <summary file> <body file>
# Prints `version=<version>` and `changed=<true|false>` for $GITHUB_OUTPUT.
# When changed is true, writes the release PR body to <body file>: the summary,
# then the version's changelog section.
set -euo pipefail

crate=$1
summary=$2
body=$3
section="$(dirname "${BASH_SOURCE[0]}")/changelog-section.sh"

IFS=$'\t' read -r version manifest < <(
  cargo metadata --format-version 1 --no-deps |
    jq -r --arg c "$crate" '.packages[] | select(.name == $c) | [.version, .manifest_path] | @tsv'
)
echo "version=$version"
changelog="$(dirname "$manifest")/CHANGELOG.md"

# The changelog template ends each section with a blank line, which leaves a
# new changelog ending in two newlines.
if [[ -f $changelog ]]; then
  printf '%s\n' "$(<"$changelog")" >"$changelog"
fi

# release-plz bumps the version even when its changelog config skips every
# commit, and then writes no section.
if [[ -n $(git status --porcelain) ]] && notes=$("$section" "$changelog" "$version"); then
  printf '%s\n\n%s\n' "$(<"$summary")" "$notes" >"$body"
  echo "changed=true"
else
  echo "changed=false"
fi
