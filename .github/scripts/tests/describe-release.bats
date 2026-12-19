#!/usr/bin/env bats
# Tests for describe-release.sh against a throwaway crate released at 1.0.0.

bats_require_minimum_version 1.5.0

setup() {
  script="$BATS_TEST_DIRNAME/../describe-release.sh"
  summary="$BATS_TEST_TMPDIR/summary.md"
  body="$BATS_TEST_TMPDIR/body.md"
  echo '* demo: 1.0.0 -> 1.0.1' >"$summary"

  git init -q -b main "$BATS_TEST_TMPDIR/repo"
  cd "$BATS_TEST_TMPDIR/repo" || exit
  mkdir src
  touch src/lib.rs
  manifest 1.0.0
  printf '# Changelog\n\n## [1.0.0]\n\n- First.\n' >CHANGELOG.md
  git add -A
  git -c user.name=test -c user.email=test@example.com commit -q -m "initial"
}

manifest() {
  printf '[package]\nname = "demo"\nversion = "%s"\nedition = "2021"\n' "$1" >Cargo.toml
}

@test "an untouched tree has nothing to release" {
  run --separate-stderr "$script" demo "$summary" "$body"
  [ "$status" -eq 0 ]
  [ "$output" = $'version=1.0.0\nchanged=false' ]
}

@test "a version bump with no changelog section has nothing to release" {
  manifest 1.0.1

  run --separate-stderr "$script" demo "$summary" "$body"
  [ "$status" -eq 0 ]
  [ "$output" = $'version=1.0.1\nchanged=false' ]
}

@test "a release is described by the summary and its changelog section" {
  manifest 1.0.1
  printf '# Changelog\n\n## [1.0.1]\n\n- Second.\n\n## [1.0.0]\n\n- First.\n\n' >CHANGELOG.md

  run --separate-stderr "$script" demo "$summary" "$body"
  [ "$status" -eq 0 ]
  [ "$output" = $'version=1.0.1\nchanged=true' ]
  grep -qF '1.0.0 -> 1.0.1' "$body"
  grep -qF -- '- Second.' "$body"
  run ! grep -qF -- '- First.' "$body"
}
