# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

<!-- markdownlint-disable -->

## [1.1.1](https://github.com/JP-Ellis/enphase-api/compare/enphase-bridge/v1.1.0...enphase-bridge/v1.1.1) - _2026-12-25_

### ⚙️ Miscellaneous Tasks

-   Give every `must_use` a reason


## [1.1.0](https://github.com/JP-Ellis/enphase-api/compare/enphase-bridge/v1.0.0...enphase-bridge/v1.1.0) - _2026-12-19_

### 🚀 Features

-   _(bridge)_ [**breaking**] Replace the panels switch with a system production switch

### 🐛 Bug Fixes

-   _(bridge)_ Publish the grid profile as its profile id

### 📦 enphase-api

-   _(enphase-api)_ Release v2.1.0


## [1.0.0](https://github.com/JP-Ellis/enphase-api/releases/tag/enphase-bridge/v1.0.0) - _2026-12-19_

### 🚀 Features

-   _(bridge)_ [**breaking**] Rebuild the run loop on the 2.0 Envoy with an MQTT mode flag
-   _(bridge)_ Generate HA discovery from the entity table
-   _(bridge)_ Store any entity's state and availability
-   _(bridge)_ Parse and apply commands for every control
-   _(bridge)_ Read telemetry, limits and per-inverter power by source
-   _(bridge)_ Describe every entity in one table
-   _(bridge)_ [**breaking**] Move every setting under ENPHASE_ and add a static token source
-   _(bridge)_ Two-task run loop, SIGTERM, resilience config
-   _(bridge)_ Per-entity poll and command-apply with revert
-   _(bridge)_ Last-known-good state cache with per-entity availability
-   _(bridge)_ Collapse zero-export into the export-limit command
-   _(bridge)_ Discovery for reachability + per-entity availability
-   _(bridge)_ Per-entity availability and reachability topics
-   _(bridge)_ Classify Envoy errors as reachable vs unreachable
-   _(bridge)_ Async MQTT run loop, CLI, and systemd unit
-   _(bridge)_ Collect device state for publishing
-   _(bridge)_ MQTT command dispatch to Enphase controls
-   _(bridge)_ EnphaseControls trait and Envoy adapter
-   _(bridge)_ Command/state payload codec
-   _(bridge)_ HA MQTT discovery configs and topic layout
-   _(bridge)_ Scaffold enphase-bridge workspace crate

### 🐛 Bug Fixes

-   _(bridge)_ Build at a release tag
-   _(bridge)_ Format optimistic export limits like read-back values
-   _(bridge)_ Stop promptly on a shutdown signal during a poll or command
-   _(bridge)_ Debounce reachability on whether the gateway answered
-   _(bridge)_ Hold publishes until the worker handles Connected
-   _(bridge)_ Never park the worker in the MQTT request queue
-   _(bridge)_ Satisfy clippy in the command module
-   _(bridge)_ Satisfy clippy in the enumerate denial handling
-   _(bridge)_ Keep starting when the gateway refuses the inverter list
-   [**breaking**] Decode responses that omit an identifying field
-   _(bridge)_ Ease the token-source upgrade path and redact passwords
-   _(bridge)_ [**breaking**] Adopt the 2.0 API and address inverters by control EID
-   _(lint)_ Drop select! expectations clippy 1.100 leaves unfulfilled
-   _(bridge)_ Compile the shutdown signal on non-unix targets
-   _(bridge)_ Gate publishing on the broker connection, surface driver exit
-   _(bridge)_ Validate --export-limit-max is finite and positive
-   _(bridge)_ Keep a failed read from publishing an entity online
-   _(bridge)_ Debounce the unreachable transition against flapping
-   _(bridge)_ Validate command input and guard non-finite watt formatting
-   _(bridge)_ Prevent publish-queue deadlock before the broker connects
-   _(bridge)_ Address review findings — retry, discovery refresh, commissioned flag

### 📦 enphase-api

-   _(enphase-api)_ Release v2.0.0

### 🚜 Refactor

-   [**breaking**] Share one set of ENPHASE_ environment variables
-   _(bridge)_ Run on the multi-threaded runtime now that Envoy is Send
-   _(bridge)_ Correct discovery/retry docs, widen availability test

### 🎨 Styling

-   Reflow bridge run docs and indent the eid_impls macro body

### 📚 Documentation

-   _(bridge)_ Complete rustdoc sections and align the CLI description
-   Stop linking the private MAX_BACKOFF from public docs

### 🧪 Testing

-   _(bridge)_ Table the malformed-path cases
-   Capture fixtures from a live gateway and align models
-   _(bridge)_ Cover the run loop by extracting its decision logic
-   _(bridge)_ Run the reachability classification tests in CI

### ⚙️ Miscellaneous Tasks

-   _(ci)_ Release the bridge when the library releases
-   _(ci)_ Build bridge binaries with cargo-dist
