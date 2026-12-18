# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

<!-- markdownlint-disable -->
## [2.0.0](https://github.com/JP-Ellis/enphase-api/compare/v1.0.0...v2.0.0) - _2026-12-18_

### 🚀 Features

-   _(bridge)_ [**breaking**] Rebuild the run loop on the 2.0 Envoy with an MQTT mode flag
-   _(bridge)_ Generate HA discovery from the entity table
-   _(bridge)_ [**breaking**] Move every setting under ENPHASE_ and add a static token source
-   Read the firmware manager config and update state
-   [**breaking**] Let inventory reads ask for deep status and deleted devices
-   Send one request at a time to the gateway by default
-   _(grid-profile)_ Add profile details, inverter phases and status, and profile definitions
-   Add inverter status, PV limit and site limit settings
-   _(meters)_ Stream live meter frames
-   _(meters)_ Add meter, CT, report and live-data endpoints
-   _(telemetry)_ Add production and energy endpoints
-   _(system)_ Add gateway info, summary, event tables, cloud reporting and tariff
-   [**breaking**] Add Send Envoy handle with builder, session handling and raw-request methods
-   _(auth)_ [**breaking**] Fetch tokens via the Enlighten JSON flow; EntrezForm keeps the form flow
-   _(auth)_ Add Token, TokenProvider and TokenStore
-   [**breaking**] Add 2.0 error type, ID newtypes and open enums
-   _(bridge)_ Classify Envoy errors as reachable vs unreachable
-   _(bridge)_ Scaffold enphase-bridge workspace crate
-   _(envoy)_ Add optional 0600 on-disk token cache
-   _(envoy)_ Self-authenticating client with refresh on Unauthorized
-   _(envoy)_ Add inverter enumeration via /inventory.json
-   _(envoy)_ Map HTTP 401 to a distinct Unauthorized error
-   _(envoy)_ Add grid-profile package upload
-   _(envoy)_ Add grid-profile read and select
-   _(envoy)_ Add DPEL export-limit control

### 🐛 Bug Fixes

-   Percent-encode colons in request path segments
-   Accept a meter stream served without text/event-stream
-   [**breaking**] Decode responses that omit an identifying field
-   Harden the meter stream reader
-   Reject empty path segments
-   Back off when a refreshed token is itself near expiry
-   Keep the fixture capture gentle on a slow gateway
-   Address final review of the endpoint coverage branch
-   Reject dot path segments and back off after a failed token refresh
-   Report a failed login body read as a transport error
-   Show TokenExpired as unix seconds
-   Reject base URLs with credentials or a path
-   [**breaking**] Drop the crate-root AuthError re-export
-   Keep a valid token when the gateway session or the cloud fails
-   _(bridge)_ [**breaking**] Adopt the 2.0 API and address inverters by control EID
-   Keep escape-hatch requests on the gateway origin and check JWTs with GET
-   _(auth)_ Treat non-UTF8 token files as unparsable
-   _(envoy)_ Gate token-cache 0600 hardening behind cfg(unix)
-   _(envoy)_ Make token-cache writes best-effort and redact credentials in Debug

### 🚜 Refactor

-   [**breaking**] Share one set of ENPHASE_ environment variables
-   [**breaking**] Move endpoints onto area accessors
-   Move Envoy tests into their own file
-   _(envoy)_ Escape grid-profile id and tighten DPEL tests

### 🎨 Styling

-   Reflow bridge run docs and indent the eid_impls macro body
-   Move [features] ahead of the dependency tables

### 📚 Documentation

-   Describe the per-crate release flow
-   Plan the split release workflows
-   Design split release workflows for the library and bridge
-   _(bridge)_ Complete rustdoc sections and align the CLI description
-   Note that inverter power mode needs an installer token
-   Add a crate overview and quick-start example

### 🧪 Testing

-   Check out fixtures with LF line endings on every platform
-   Check an open stream leaves room for other requests
-   Check the tariff round trip keeps unknown fields at every level
-   Capture fixtures from a live gateway and align models
-   Add a minimal-body decode table and capture every read endpoint
-   Cover session-setup failures, store fallback and escape-hatch writes
-   Cover unknown envelope fields in the export-limit round trip

### ⚙️ Miscellaneous Tasks

-   _(ci)_ Release the bridge when the library releases
-   _(ci)_ Keep release commits out of changelogs and allow release re-runs
-   _(ci)_ Keep a release tag off later manifest commits
-   _(ci)_ Build bridge binaries with cargo-dist
-   _(ci)_ Publish the library from v tags
-   _(ci)_ Open one draft release PR per crate
-   _(ci)_ Configure release-plz per crate
-   _(ci)_ Add release tagging and changelog scripts
-   Retry flaky tests three times without back-off
-   _(scripts)_ Sanitize fixture JWTs to a parseable token
-   Replace direnv with mise env
-   Measure coverage across the whole workspace
-   Allow 80-char subjects and 100-char bodies
-   _(renovate)_ Group the rust toolchain pins
-   Add codecov config with tolerance
-   Pin the rust toolchain
-   Silence new clippy lints
-   Update to tombi and prek


## [1.0.0](https://github.com/JP-Ellis/enphase-api/releases/tag/v1.0.0) - _2026-03-17_

### 🚀 Features

-   [**breaking**] Change api to be async
-   Add fetching of power state
-   Initial client implementation

### 📚 Documentation

-   Update readme with async api
-   Update readme

### 🧪 Testing

-   Add unit tests from fixtures

### ⚙️ Miscellaneous Tasks

-   Add release-plz workflow and configuration
-   Remove multiple crate lint
-   _(ci)_ Replace pre-commit with prek
-   Update biome schema
-   Remove unused prek hooks
-   Fix new clippy lints
-   _(ci)_ Disable tests for now
-   Initial commit
