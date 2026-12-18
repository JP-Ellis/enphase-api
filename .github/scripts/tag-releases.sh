#!/usr/bin/env bash
# Tags each given crate whose current version has no tag yet and has a
# changelog section, i.e. each crate whose release PR just merged, and
# pushes the tag. Each tag goes in its own push: GitHub fires no events
# for a push of more than three tags.
#
# Usage: tag-releases.sh <remote> <crate>=<tag-prefix>[:published] ...
#   :published  the crate is on crates.io; a version already published
#               there is never tagged.
# Env: CRATES_IO_API (default https://crates.io/api/v1/crates)
set -euo pipefail

remote=$1
shift
crates_io=${CRATES_IO_API:-https://crates.io/api/v1/crates}
section="$(dirname "${BASH_SOURCE[0]}")/changelog-section.sh"
metadata=$(cargo metadata --format-version 1 --no-deps)

for spec in "$@"; do
  name=${spec%%=*}
  prefix=${spec#*=}
  published=false
  if [[ $prefix == *:published ]]; then
    published=true
    prefix=${prefix%:published}
  fi

  IFS=$'\t' read -r version manifest < <(
    jq -r --arg name "$name" \
      '.packages[] | select(.name == $name) | [.version, .manifest_path] | @tsv' <<<"$metadata"
  )
  changelog="$(dirname "$manifest")/CHANGELOG.md"
  tag="$prefix$version"

  git rev-parse -q --verify "refs/tags/$tag" >/dev/null && continue
  # A version with no changelog section was never released through a
  # release PR, such as a crate's first version before its first release.
  if [[ ! -f $changelog ]] || ! "$section" "$changelog" "$version" >/dev/null 2>&1; then
    continue
  fi
  # Published but untagged means a manual publish, never a release PR
  # merge: tagging would start a second release.
  if $published && curl -fso /dev/null -A 'enphase-api release workflow' "$crates_io/$name/$version"; then
    echo "::warning::$name $version is on crates.io but has no $tag tag; not tagging it."
    continue
  fi
  # The release commit is the later of the last first-parent commits that
  # set the version and that touched the changelog: the release PR's squash
  # merge, or its last such commit after a rebase merge. Later commits that
  # touch the manifest without changing the version are not part of it.
  log=(git log -1 --first-parent --diff-merges=first-parent --no-patch --format=%H)
  set_version=$("${log[@]}" -G "^version *= *\"${version//./\\.}\"" -- "$manifest")
  changed_log=$("${log[@]}" -- "$changelog")
  commit=$changed_log
  if [[ -n $set_version ]] && git merge-base --is-ancestor "$changed_log" "$set_version"; then
    commit=$set_version
  fi
  git tag -a "$tag" -m "$tag" "$commit"
  git push -q "$remote" "refs/tags/$tag"
  echo "$tag"
done
