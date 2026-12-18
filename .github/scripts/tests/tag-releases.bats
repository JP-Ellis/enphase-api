#!/usr/bin/env bats
# Tests for tag-releases.sh against a throwaway workspace with a bare origin.

bats_require_minimum_version 1.5.0

setup() {
  script="$BATS_TEST_DIRNAME/../tag-releases.sh"
  repo="$BATS_TEST_TMPDIR/repo"
  export CRATES_IO_API="file://$BATS_TEST_TMPDIR/registry"
  export GIT_AUTHOR_NAME=test GIT_AUTHOR_EMAIL=test@example.com
  export GIT_COMMITTER_NAME=test GIT_COMMITTER_EMAIL=test@example.com

  git init -q --bare "$BATS_TEST_TMPDIR/origin.git"
  git init -q -b main "$repo"
  cd "$repo" || exit
  git remote add origin "$BATS_TEST_TMPDIR/origin.git"
  mkdir -p src crates/enphase-bridge/src "$BATS_TEST_TMPDIR/registry"
  manifest . enphase-api 1.0.0 '[workspace]
members = ["crates/enphase-bridge"]'
  manifest crates/enphase-bridge enphase-bridge 0.1.0
  touch src/lib.rs
  echo 'fn main() {}' >crates/enphase-bridge/src/main.rs
  changelog . 1.0.0
  echo target >.gitignore
  commit "initial"
  git tag -a v1.0.0 -m v1.0.0
  git push -q origin main refs/tags/v1.0.0
}

# Writes <dir>/Cargo.toml for crate <name> at <version>, with optional extra TOML.
manifest() {
  printf '[package]\nname = "%s"\nversion = "%s"\nedition = "2021"\n\n%s\n' "$2" "$3" "${4:-}" >"$1/Cargo.toml"
}

# Prepends a `## [<version>]` section to <dir>/CHANGELOG.md.
changelog() {
  local file="$1/CHANGELOG.md" old=""
  [[ -f $file ]] && old=$(<"$file")
  printf '# Changelog\n\n## [%s]\n\n- Change.\n\n%s\n' "$2" "${old#"# Changelog"}" >"$file"
}

commit() {
  git add -A
  git commit -q -m "$1"
  git rev-parse HEAD
}

run_script() {
  run "$script" origin enphase-api=v:published enphase-bridge=enphase-bridge/v
}

@test "does not tag a version with no changelog section" {
  run_script
  [ "$status" -eq 0 ]
  [ -z "$output" ]
  [ "$(git tag)" = "v1.0.0" ]
}

@test "tags a squash-merged release on its merge commit" {
  changelog crates/enphase-bridge 0.1.0
  release=$(commit "chore(enphase-bridge): release v0.1.0")

  run_script
  [ "$status" -eq 0 ]
  [ "$output" = "enphase-bridge/v0.1.0" ]
  [ "$(git rev-parse 'enphase-bridge/v0.1.0^{commit}')" = "$release" ]
  git ls-remote --exit-code --tags origin refs/tags/enphase-bridge/v0.1.0
}

@test "tags the last release commit after a rebase merge" {
  manifest crates/enphase-bridge enphase-bridge 0.2.0
  commit "chore(enphase-bridge): release v0.2.0"
  changelog crates/enphase-bridge 0.2.0
  edit=$(commit "docs(enphase-bridge): edit the release notes")

  run_script
  [ "$status" -eq 0 ]
  [ "$output" = "enphase-bridge/v0.2.0" ]
  [ "$(git rev-parse 'enphase-bridge/v0.2.0^{commit}')" = "$edit" ]
}

@test "ignores later commits that touch neither file" {
  changelog crates/enphase-bridge 0.1.0
  release=$(commit "chore(enphase-bridge): release v0.1.0")
  echo '// later' >>src/lib.rs
  commit "feat: later change"

  run_script
  [ "$status" -eq 0 ]
  [ "$(git rev-parse 'enphase-bridge/v0.1.0^{commit}')" = "$release" ]
}

@test "ignores a later manifest commit that keeps the version" {
  changelog crates/enphase-bridge 0.1.0
  release=$(commit "chore(enphase-bridge): release v0.1.0")
  manifest crates/enphase-bridge enphase-bridge 0.1.0 '[dependencies]'
  commit "chore(deps): touch the bridge manifest"

  run_script
  [ "$status" -eq 0 ]
  [ "$(git rev-parse 'enphase-bridge/v0.1.0^{commit}')" = "$release" ]
}

@test "skips a published crate version" {
  manifest . enphase-api 1.1.0 '[workspace]
members = ["crates/enphase-bridge"]'
  changelog . 1.1.0
  commit "chore(enphase-api): release v1.1.0"
  mkdir -p "$BATS_TEST_TMPDIR/registry/enphase-api"
  touch "$BATS_TEST_TMPDIR/registry/enphase-api/1.1.0"

  run_script
  [ "$status" -eq 0 ]
  [[ $output == *"::warning::"* ]]
  run ! git rev-parse -q --verify refs/tags/v1.1.0
}

@test "skips an existing tag" {
  changelog crates/enphase-bridge 0.1.0
  commit "chore(enphase-bridge): release v0.1.0"
  run_script
  [ "$output" = "enphase-bridge/v0.1.0" ]

  run_script
  [ "$status" -eq 0 ]
  [ -z "$output" ]
}
