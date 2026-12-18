# Split release workflows: library and bridge

## Intent

The workspace ships two things on separate cadences:

-   `enphase-api`, the library: published to crates.io, tagged `vX.Y.Z`.
-   `enphase-bridge`, the MQTT bridge binary: never on crates.io (`publish = false`).
  Its release produces prebuilt binaries attached to a GitHub Release, tagged
  `enphase-bridge/vX.Y.Z`.

Each crate keeps its own version and changelog. Each one releases through the same flow:

1.  A push to `main` opens or refreshes a **draft** release PR for each crate with unreleased changes.
2.  The maintainer may edit the PR (changelog wording, version) and then marks it ready.
3.  Merging the PR tags the release.
4.  The tag triggers the release itself: a crates.io publish plus a GitHub Release for the library, or a dist build plus a GitHub Release for the bridge.

The bridge is run on an x86_64 Linux server. Users may run it on a Raspberry Pi, on Windows or on a Mac. cargo-dist builds those targets without hand-written per-target jobs.

## Goals

-   One release PR per crate. Merging one never releases the other.
-   Bridge binaries for every target below, attached to the bridge's GitHub Release.
-   Hand edits to a release PR survive later pushes to `main`.
-   The library keeps its `v` tags, its crates.io trusted publishing and its `crates-io` environment.

## Non-goals

-   Installers (shell, PowerShell, Homebrew, MSI), container images, crates.io for the bridge.
-   Changing commit conventions or the changelog template.

## Anti-goals

-   Never create a tag or release that no merged release PR asked for. For example, the bridge is at `0.1.0` with no tag today, and rollout must not release it on the spot.
-   A failed crates.io publish must not leave a library GitHub Release behind.

## Approaches

-   **A. Two independent release PRs (chosen).** A per-crate matrix runs `release-plz update -p <crate>`, and `peter-evans/create-pull-request` owns each PR on a fixed branch. A script tags merged releases. Tag-triggered workflows do the release. The user picked this option because the crates have separate cadences.
-   **B. One combined release-plz PR.** Simpler, but merging it releases every crate with changes. The maintainer would have to strip unwanted bumps by hand. Rejected.

Prior art: `pact-foundation/pact-reference`, specifically `.github/workflows/release-pr.yml`, `release-crate.yml`, `publish-crate.yml`, `release.yml`, `dist-workspace.toml` and `.github/scripts/{tag-releases,changelog-section,release-summary}.sh`. Adapt those files. Do not reinvent them.

## Design

### release-plz config (`release-plz.toml`)

release-plz only computes versions and changelogs. It never tags, publishes or creates releases.

-   `[workspace]`: `git_tag_enable = false`, `git_release_enable = false`, `publish = false`, `changelog_update = true`, `semver_check = true`. The existing `[changelog]` section stays.
-   `[[package]] enphase-api`: `git_tag_name = "v{{ version }}"`, `changelog_path = "CHANGELOG.md"`. Its versions are compared against crates.io.
-   `[[package]] enphase-bridge`: `git_only = true`, `git_tag_name = "enphase-bridge/v{{ version }}"`, `changelog_path = "crates/enphase-bridge/CHANGELOG.md"`, and the bridge's `enphase-api` dependency carries a version requirement. Every library _release_ counts as a bridge change: the library release PR updates that requirement in the bridge's manifest, so the merged release commit opens or refreshes the bridge PR with a patch bump and an `enphase-api` changelog entry. Library commits between releases do not touch the bridge. (`changelog_include` does nothing when release-plz runs one crate at a time.) With no tag present, release-plz treats the bridge as an initial release, so the first bridge PR proposes `0.1.0`.

The current changelog `tag_pattern` (`^v…`) only matches library tags. It must be per-package, or removed if release-plz derives it from `git_tag_name`. The builder must verify that the bridge changelog's compare links and the sections it detects are correct.

### Release PR workflow (`.github/workflows/release-pr.yml`, replaces `release-plz.yml`)

This workflow triggers on pushes to `main` and is serialised by `concurrency: release-pr`, with no cancellation.

-   **`tag` job.** It runs first, using the GitHub App token so the tag pushes start other workflows. It calls `tag-releases.sh`.
-   **`prepare` job.** A matrix over `{crate: enphase-api}` and `{crate: enphase-bridge}`. Each branch is `release/<crate>`. The job follows pact-reference's `prepare` job:
    -   It skips the crate while that crate's latest tag is not yet on crates.io (library only).
    -   It stops regenerating a PR that has commits not made by the bot, and leaves a one-time comment saying so.
    -   It runs `release-plz update -p <crate>` and opens or updates a **draft** PR titled `chore(<crate>): release v<version>`. The PR body holds the release-plz summary plus the new changelog section.
    -   It closes the PR when nothing is left to release.

### Tagging (`.github/scripts/tag-releases.sh`)

The script is adapted from pact-reference, and each crate's tag format comes from its config, for example arguments `enphase-api=v enphase-bridge=enphase-bridge/v`. It creates a tag for a crate only when all of these hold:

-   No tag exists yet for the crate's current version.
-   The crate's changelog has a section for that version (checked with `changelog-section.sh`). This check stops rollout from tagging the bridge's existing `0.1.0`, because the bridge has no changelog yet.
-   For crates published to crates.io: the version is not already on crates.io.

The tag goes on the last commit the release PR landed: the latest first-parent commit that touched the crate's changelog or manifest. Release PRs are normally squash-merged, so that commit is the merge itself. The rule also holds for a rebase merge. pact-reference's rule ("the commit that set the version") would fail here: it would tag the bridge's first release on the commit that created its manifest. Each tag is pushed separately.

### Library release (`.github/workflows/release-crate.yml` + `publish-crate.yml`)

-   Triggered by tags matching `v[0-9]+.[0-9]+.[0-9]+*`.
-   `publish-crate.yml` publishes to crates.io through `rust-lang/crates-io-auth-action` in the `crates-io` environment. It skips a version that is already published so that re-runs succeed.
-   The `release` job then creates the GitHub Release, with notes from `changelog-section.sh CHANGELOG.md <version>`. It is marked as the repository's Latest release.

### Bridge release (dist)

-   dist config is kept in `dist-workspace.toml` or `[workspace.metadata.dist]` (builder's call). Settings:
    -   workspace `dist = false`, bridge `dist = true`.
    -   `ci = "github"` and `installers = []`.
    -   `allow-dirty = ["ci"]`.
    -   `pr-run-mode = "upload"`.
    -   Pinned `github-action-commits` so that Renovate can track them.
-   Targets: `x86_64-unknown-linux-musl`, `aarch64-unknown-linux-musl`, `x86_64-apple-darwin`, `aarch64-apple-darwin`, `x86_64-pc-windows-msvc`. Also `armv7-unknown-linux-musleabihf` for 32-bit Pis, if dist supports it without custom containers. Drop it otherwise and record the reason.
-   Archives include `README.md`, `LICENSE` and `crates/enphase-bridge/enphase-bridge.service`.
-   Hand edits to the generated `release.yml` (marked `# hand edit`):
    -   The tag trigger only matches `enphase-bridge/v[0-9]+.[0-9]+.[0-9]+*`.
    -   A `pull_request` trigger runs the full build only for non-draft PRs from `release/enphase-bridge`. Marking the bridge PR ready therefore rehearses every target before merge.
-   `build.rs` derives the version from `git describe --match 'enphase-bridge/*'`. Build jobs need full history and tags (`fetch-depth: 0`), or a release binary reports the wrong version.
-   Bridge releases are never marked Latest, because only the library holds that label. Use dist's setting if one exists; otherwise a post-announce job clears the label.
-   GitHub Release notes come from the bridge changelog section. If dist cannot read `crates/enphase-bridge/CHANGELOG.md`, a post-announce job rewrites the notes using `changelog-section.sh`.

## Constraints

-   Tags must be pushed with the GitHub App token (`RELEASE_APP_ID` / `RELEASE_APP_PRIVATE_KEY`). Tags pushed with `GITHUB_TOKEN` trigger no workflows.
-   Actions are pinned to commit SHAs with a version comment, as the existing workflows do.
-   Tools in CI (release-plz, dist) are installed at pinned versions, either through `mise.toml` or pinned actions.

## Left to the builder

-   Where the dist config lives, and the exact dist version.
-   Whether to keep `release-summary.sh`. It is only needed if the summaries from `semver_check` render badly.
-   How the aarch64 musl build is done: a native `ubuntu-24.04-arm` runner, or dist's default cross toolchain. The builder must confirm that `aws-lc-rs`, pulled in through rustls, builds for every target.
