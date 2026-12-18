# Split Release Workflows Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Give `enphase-api` and `enphase-bridge` independent release PRs. Merging a release PR tags it. A `v*` tag publishes the library to crates.io. An `enphase-bridge/v*` tag builds the bridge binaries with cargo-dist.

**Architecture:** Only `release-plz update` is used, run once per crate in a matrix. `peter-evans/create-pull-request` owns one draft PR per crate on the `release/<crate>` branch. After each push to `main`, a shell script tags merged releases. Tag-triggered workflows then do the releasing: `release-crate.yml` for the library and the dist-generated `release.yml` for the bridge.

**Tech Stack:** GitHub Actions, release-plz (CLI), cargo-dist 0.34.0, bash, bats-core for the script tests.

**Spec:** `docs/superpowers/specs/2026-12-19-split-release-workflows-design.md`. Prior art: `pact-foundation/pact-reference`, files `.github/workflows/{release-pr,release-crate,publish-crate,release}.yml`, `dist-workspace.toml` and `.github/scripts/{tag-releases,changelog-section}.sh`. Read these with `gh api repos/pact-foundation/pact-reference/contents/<path> --jq .content | base64 -d`.

## Global Constraints

-   Tag formats: the library uses `v{{ version }}` and the bridge uses `enphase-bridge/v{{ version }}`.
-   Release PR branches are `release/enphase-api` and `release/enphase-bridge`. PR title and commit message: `chore(<crate>): release v<version>`.
-   Release PRs open as **drafts**.
-   Tags are pushed with the GitHub App token: `vars.RELEASE_APP_ID` and `secrets.RELEASE_APP_PRIVATE_KEY`.
-   The crates.io publish runs in environment `crates-io` through `rust-lang/crates-io-auth-action@3268eb413133e2960fa4ae0e963ca76380c54cd9  # v1.0.6`.
-   Pin every action to a commit SHA with a `# vX.Y.Z` comment. Reuse the SHAs already in `.github/workflows/test.yml` and `release-plz.yml` for actions that appear there.
-   Only library releases are marked Latest. Bridge releases are created with Latest off.
-   Bridge targets: `x86_64-unknown-linux-musl`, `aarch64-unknown-linux-musl`, `x86_64-apple-darwin`, `aarch64-apple-darwin`, `x86_64-pc-windows-msvc`. Add `armv7-unknown-linux-musleabihf` only if Task 5 Step 2 shows dist supports it.
-   No installers. Bridge archives include `README.md`, `LICENSE` and `crates/enphase-bridge/enphase-bridge.service`.
-   Workflow comments describe current behaviour and use `# MARK: Name` section markers. Hand edits to `release.yml` are marked `# hand edit:`.
-   Commits follow Conventional Commits (allowed types are in `committed.toml`) and end with `Assisted-by: Claude Code:claude-opus-5-5`.

## Review Focus

1.  **Rollout on an untagged `0.1.0` bridge.** The first push to `main` must not tag `enphase-bridge/v0.1.0`, because no bridge changelog exists. Covered in Task 1 (`does not tag a version with no changelog section`).
2.  **Rebase-merged release PR with an edit commit.** The tag must land on the last commit that touched the changelog or manifest, not on the commit that set the version. Covered in Task 1 (`tags the last release commit after a rebase merge`).
3.  **Unrelated commits after the release merge in the same push.** The tag must still land on the release commit, not on `HEAD`. Covered in Task 1 (`ignores later commits that touch neither file`).
4.  **Re-running a tag workflow after a partial failure.** The publish must skip a version that is already on crates.io, and creating the GitHub Release must be idempotent. Covered in Task 4 Step 1 (design check) and Step 3.
5.  **Library already published but untagged** (a manual publish). The script must warn and not tag. Covered in Task 1 (`skips a published crate version`).

---

### Task 1: Tagging and changelog helper scripts

**Files:**

-   Create: `.github/scripts/changelog-section.sh`
-   Create: `.github/scripts/tag-releases.sh`
-   Create: `.github/scripts/tests/tag-releases.bats`
-   Modify: `mise.toml` (add `"aqua:bats-core/bats-core" = "1"`)
-   Modify: `.github/workflows/test.yml` (new `scripts` job; add it to `complete.needs`)

**Interfaces:**

-   Produces: `changelog-section.sh <CHANGELOG.md> <version>`. It prints the body of `## [<version>]…` up to the next level-two heading and exits 1 when the section is missing. Port it verbatim from pact-reference.
-   Produces: `tag-releases.sh <remote> <crate>=<tag-prefix>[:published] ...`. Example: `tag-releases.sh origin enphase-api=v:published enphase-bridge=enphase-bridge/v`. It prints each tag it pushes, one per line. The crate's manifest and changelog paths come from `cargo metadata --no-deps`, with the changelog at `<manifest dir>/CHANGELOG.md`. Set `CRATES_IO_API` (default `https://crates.io/api/v1/crates`) so tests can point it at a stub.

For each crate argument, the script runs in this order:

1.  Skip the crate if the tag `<prefix><version>` exists.
2.  Skip the crate if `changelog-section.sh` fails for the version.
3.  If the crate is marked `:published` and `curl -fs "$CRATES_IO_API/<crate>/<version>"` succeeds, print `::warning::` and skip.
4.  Otherwise create an annotated tag on `git log -1 --first-parent --format=%H -- <changelog> <manifest>` and push it separately.

-   [ ] **Step 1: Write the failing tests** in `.github/scripts/tests/tag-releases.bats`. `setup` builds a throwaway repo with a bare `origin`, a two-member workspace (root crate `enphase-api` at `1.0.0` with a `CHANGELOG.md`, and `crates/enphase-bridge` at `0.1.0` with no changelog), and the tag `v1.0.0` on the initial commit. Point `CRATES_IO_API` at `file://$BATS_TEST_TMPDIR/registry`, so a "published" version is a file that exists there. Write one `@test` per row:

| Test | Setup | Assert |
| --- | --- | --- |
| `does not tag a version with no changelog section` | as built | output empty, `git tag` = `v1.0.0` only |
| `tags a squash-merged release on its merge commit` | commit bridge `CHANGELOG.md` with `## [0.1.0]` | output `enphase-bridge/v0.1.0`; `git rev-parse enphase-bridge/v0.1.0^{commit}` = that commit; tag present on `origin` |
| `tags the last release commit after a rebase merge` | commit bumping manifest to `0.2.0`, then a commit editing the changelog `## [0.2.0]` | tag points at the second commit |
| `ignores later commits that touch neither file` | release commit, then a commit touching `src/` | tag points at the release commit |
| `skips a published crate version` | bump `enphase-api` to `1.1.0` with a changelog section, create `registry/enphase-api/1.1.0` | no `v1.1.0` tag; output contains `::warning::` |
| `skips an existing tag` | run the script twice after a release commit | second run prints nothing |

-   [ ] **Step 2: Run the tests and verify they fail.** Run `mise x -- bats .github/scripts/tests`. Expected: every test fails because `tag-releases.sh` does not exist.

-   [ ] **Step 3: Implement both scripts.** Use `set -euo pipefail`, keep them executable, and use `cargo metadata | jq` for name, version and manifest path, as pact-reference's script does.

-   [ ] **Step 4: Run the tests and verify they pass.** Run `mise x -- bats .github/scripts/tests` (expected: 6 tests, 0 failures). Then run `prek run --files .github/scripts/*.sh .github/scripts/tests/*` (expected: shellcheck and shfmt pass).

-   [ ] **Step 5: Add the CI job.** Add a `scripts` job to `test.yml`: checkout, `bats-core/bats-action@3566550e0f594451ac0f58fcbfdeca93aa29a45e  # 4.1.0`, `bats .github/scripts/tests`. Rust is already on the runner for `cargo metadata`. Add `scripts` to `complete.needs`. Check with `actionlint .github/workflows/test.yml` (expected: no output).

-   [ ] **Step 6: Commit** with message `ci: add release tagging and changelog scripts`.

### Task 2: Per-crate release-plz config

**Files:**

-   Modify: `release-plz.toml`

**Interfaces:**

-   Produces: `release-plz update -p <crate> --config release-plz.toml` writes that crate's version bump and changelog section only.

-   [ ] **Step 1: Rewrite `[workspace]` and add package sections.** Keep the existing `[changelog]` header, body and parsers. Set:
    -   `[workspace]`: `git_tag_enable = false`, `git_release_enable = false`, `publish = false`, `changelog_update = true`, `semver_check = true`. Delete `pr_draft` and `publish_allow_dirty`.
    -   `[[package]] name = "enphase-api"`: `git_tag_name = "v{{ version }}"`, `changelog_path = "CHANGELOG.md"`.
    -   `[[package]] name = "enphase-bridge"`: `git_only = true`, `git_tag_name = "enphase-bridge/v{{ version }}"`, `changelog_path = "crates/enphase-bridge/CHANGELOG.md"`. The bridge's `enphase-api` dependency gains `version = "1.0.0"`, so a library release PR updates it and releases the bridge.
    -   Remove `[changelog].tag_pattern` if release-plz derives tags from `git_tag_name`. Otherwise move it per package. Check the release-plz config docs.
    -   Add a header comment: `.github/workflows/release-pr.yml` runs `update` per crate, `tag-releases.sh` creates tags, and tag workflows release.

-   [ ] **Step 2: Rehearse the bridge in a scratch clone.** Run `git clone -q . "$TMPDIR/rp" && cd "$TMPDIR/rp" && mise x aqua:release-plz/release-plz -- release-plz update -p enphase-bridge --config release-plz.toml && git status --short`. Expected:
    -   Only `crates/enphase-bridge/CHANGELOG.md` is created.
    -   Its first section is `## [0.1.0]`.
    -   It lists commits that touch the bridge and commits that touch the library.
    -   `Cargo.toml` versions are unchanged.

-   [ ] **Step 3: Rehearse the library the same way** with `-p enphase-api`. Expected:
    -   Only the root `CHANGELOG.md` and the root `Cargo.toml` change. `Cargo.lock` may change too.
    -   The new section holds no bridge-only commits, for example none with the `bridge` scope.

-   [ ] **Step 4: Commit** with message `ci: configure release-plz per crate`.

### Task 3: Release PR workflow

**Files:**

-   Create: `.github/workflows/release-pr.yml`
-   Delete: `.github/workflows/release-plz.yml`
-   Modify: `mise.toml` (pin `"aqua:release-plz/release-plz"` to the current `mise latest`)

**Interfaces:**

-   Consumes: `tag-releases.sh` and `changelog-section.sh` (Task 1), `release-plz.toml` (Task 2).
-   Produces: draft PRs on `release/enphase-api` and `release/enphase-bridge`.

-   [ ] **Step 1: Write the workflow.** Adapt pact-reference's `release-pr.yml`:
    -   Trigger on `push` to `main`, with `concurrency: release-pr` and `cancel-in-progress: false`.
    -   Job `tag`: app token, checkout (`fetch-depth: 0`, app token), git identity from the app slug, Rust toolchain. Then run `.github/scripts/tag-releases.sh origin enphase-api=v:published enphase-bridge=enphase-bridge/v`.
    -   Job `prepare`: `needs: tag`, matrix `crate: [enphase-api, enphase-bridge]`, `BRANCH: release/${{ matrix.crate }}`. Keep pact's "manual edits" gate, the paused comment, the PR open/update step and the close step.
    -   The crates.io lag check runs only when `matrix.crate == 'enphase-api'`, and it checks tag `v$version`.
    -   Install release-plz with `taiki-e/install-action@062d82859d20a0f57c83c675991076a8024f2d02  # v2.91.1` (`tool: release-plz@<pinned>`). Run `release-plz update -p "$CRATE" --config release-plz.toml`.
    -   Read the PR body changelog from `CHANGELOG.md` for the library and from `crates/enphase-bridge/CHANGELOG.md` for the bridge.
    -   Drop pact's `release-summary.sh`. The release-plz stdout goes into the body as-is.

-   [ ] **Step 2: Delete `release-plz.yml` and lint.** Run `actionlint .github/workflows/release-pr.yml`. Expected: no output.

-   [ ] **Step 3: Commit** with message `ci: open one draft release PR per crate`.

### Task 4: Library release on `v*` tags

**Files:**

-   Create: `.github/workflows/release-crate.yml`
-   Create: `.github/workflows/publish-crate.yml`

**Interfaces:**

-   Consumes: tags `vX.Y.Z` from Task 3's `tag` job, and `changelog-section.sh`.

-   [ ] **Step 1: Write `publish-crate.yml`.** It is a reusable workflow (`workflow_call`) with input `tag`. The crate is always `enphase-api`, and the version is `${tag#v}`. Steps:
    -   Check out the tag.
    -   Skip the publish if `https://crates.io/api/v1/crates/enphase-api/<version>` already exists. Use a generic User-Agent: `enphase-api release workflow`.
    -   Authenticate and run `cargo publish -p enphase-api --locked`, honouring `vars.PUBLISH_DRY_RUN`, as pact-reference does.
    -   Environment `crates-io`, permissions `contents: read` and `id-token: write`.

-   [ ] **Step 2: Write `release-crate.yml`.**
    -   Trigger on tags `v[0-9]+.[0-9]+.[0-9]+*`.
    -   Job `publish` uses `./.github/workflows/publish-crate.yml`.
    -   Job `release` (`needs: publish`, `contents: write`) writes notes with `changelog-section.sh CHANGELOG.md "${TAG#v}"`. It then runs `gh release view "$TAG" || gh release create "$TAG" --title "enphase-api $version" --notes-file … --verify-tag --latest`.

-   [ ] **Step 3: Lint.** Run `actionlint .github/workflows/release-crate.yml .github/workflows/publish-crate.yml`. Expected: no output.

-   [ ] **Step 4: Commit** with message `ci: publish the library from v tags`.

### Task 5: Bridge binaries with dist

**Files:**

-   Create: `dist-workspace.toml`
-   Create: `.github/workflows/release.yml` (generated, then hand-edited)
-   Create: `.github/workflows/release-notes.yml` (post-announce job)
-   Modify: `crates/enphase-bridge/Cargo.toml` (`[package.metadata.dist] dist = true`)

**Interfaces:**

-   Consumes: `enphase-bridge/vX.Y.Z` tags and `changelog-section.sh`.

-   [ ] **Step 1: Write `dist-workspace.toml`.**
    -   `[workspace] members = ["cargo:."]`.
    -   `[dist]`: `cargo-dist-version = "0.34.0"`, `ci = "github"`, `installers = []`, `dist = false`, the targets from Global Constraints, `include = ["README.md", "LICENSE", "crates/enphase-bridge/enphase-bridge.service"]`, `allow-dirty = ["ci"]`, `pr-run-mode = "upload"`, `post-announce-jobs = ["./release-notes"]`, `github-custom-job-permissions.release-notes = { contents = "write" }`.
    -   Pinned `[dist.github-action-commits]` for checkout, upload-artifact and download-artifact, matching the test workflow's SHAs where they overlap.
    -   Set `dist = true` in the bridge's `Cargo.toml`.

-   [ ] **Step 2: Probe armv7.** Add `armv7-unknown-linux-musleabihf` to the targets and run `dist plan --tag enphase-bridge/v0.1.0`.
    -   If the plan lists an armv7 artefact with a runner, keep it.
    -   If dist rejects it, remove it and say so in the commit body.

-   [ ] **Step 3: Generate the workflow.** Run `dist generate`, then apply these hand edits, each marked `# hand edit:`:
    -   `on.push.tags` contains only `'enphase-bridge/v[0-9]+.[0-9]+.[0-9]+*'`.
    -   `on.pull_request.types` is `[opened, synchronize, reopened, ready_for_review]`. The `plan` job gets `if: github.event_name != 'pull_request' || (!github.event.pull_request.draft && github.head_ref == 'release/enphase-bridge')`.
    -   Every checkout in the build jobs uses `fetch-depth: 0`, because `build.rs` reads `enphase-bridge/*` tags.

-   [ ] **Step 4: Write `release-notes.yml`.** It is a reusable workflow with input `plan`. It reads `announcement_tag` with jq, takes the version from `${tag##*/v}`, and runs `gh release edit "$tag" --notes-file <(changelog-section.sh crates/enphase-bridge/CHANGELOG.md "$version") --latest=false`.

-   [ ] **Step 5: Verify.** Run these three commands:
    -   `dist plan --tag enphase-bridge/v0.1.0`. Expected: one release, `enphase-bridge 0.1.0`, with archives for every target.
    -   `dist generate --check`. Expected: exits 0.
    -   `actionlint .github/workflows/release.yml .github/workflows/release-notes.yml`. Expected: no output.

-   [ ] **Step 6: Build one target locally.** Run `dist build --tag enphase-bridge/v0.1.0 --artifacts local --target x86_64-unknown-linux-musl`. If the musl target is not installed, use the host gnu target and record that. Expected: an archive under `target/distrib/` that contains `enphase-bridge`, `README.md`, `LICENSE` and `enphase-bridge.service`.

-   [ ] **Step 7: Commit** with message `ci: build bridge binaries with cargo-dist`.

### Task 6: Contributor docs

**Files:**

-   Modify: `CONTRIBUTING.md` (new `## Releases` section after the commit convention section)

-   [ ] **Step 1: Document the flow** in five to eight lines:
    -   One draft PR per crate.
    -   Edit the PR, mark it ready and squash-merge it.
    -   Tag formats.
    -   What each tag triggers.
    -   That a release PR with commits from people stops regenerating until it is closed.

-   [ ] **Step 2: Lint.** Run `prek run --files CONTRIBUTING.md`. Expected: markdownlint passes.

-   [ ] **Step 3: Commit** with message `docs: describe the per-crate release flow`.
