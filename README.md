# Enphase API

<!-- markdownlint-disable no-inline-html -->
<div align="center"><table>
    <tr>
        <td>Package</td>
        <td>
            <a href="https://crates.io/crates/enphase-api"><img src="https://img.shields.io/crates/v/enphase-api.svg" alt="Version"></a>
            <a href="https://crates.io/crates/enphase-api"><img src="https://img.shields.io/crates/d/enphase-api.svg" alt="Downloads"></a>
            <a href="https://docs.rs/enphase-api"><img src="https://docs.rs/enphase-api/badge.svg" alt="Documentation"></a>
        </td>
    </tr>
    <tr>
        <td>CI/CD</td>
        <td>
            <a
                href="https://github.com/JP-Ellis/enphase-api/actions/workflows/deploy.yml"><img
                src="https://img.shields.io/github/actions/workflow/status/JP-Ellis/enphase-api/deploy.yml?branch=main&label=CI"
                alt="CI Status"></a>
            <a
                href="https://github.com/JP-Ellis/enphase-api/actions/workflows/test.yml"><img
                src="https://img.shields.io/github/actions/workflow/status/JP-Ellis/enphase-api/test.yml?branch=main&label=tests"
                alt="Test Status"></a>
        </td>
    </tr>
    <tr>
        <td>Meta</td>
        <td>
            <a
                href="https://github.com/rust-lang/cargo"><img
                src="https://img.shields.io/badge/🦀-Cargo-blue.svg"
                alt="Cargo project"></a>
            <a href="https://github.com/rust-lang/rustfmt"><img
                src="https://img.shields.io/badge/code%20style-rustfmt-brightgreen.svg"
                alt="Code style - rustfmt"></a>
            <a href="https://github.com/rust-lang/rust-clippy"><img
                src="https://img.shields.io/badge/linting-clippy-blue.svg"
                alt="Linting - Clippy"></a>
            <a
                href="https://opensource.org/licenses/MIT"><img
                src="https://img.shields.io/badge/License-MIT-green.svg"
                alt="License"></a>
        </td>
    </tr>
    <tr>
        <td>Community</td>
        <td>
            <a
                href="https://github.com/JP-Ellis/enphase-api/issues"><img
                src="https://img.shields.io/github/issues/JP-Ellis/enphase-api.svg"
                alt="Issues"></a>
            <a
                href="https://github.com/JP-Ellis/enphase-api/discussions"><img
                src="https://img.shields.io/github/discussions/JP-Ellis/enphase-api.svg"
                alt="Discussions"></a>
            <a
                href="https://github.com/JP-Ellis/enphase-api"><img
                src="https://img.shields.io/github/stars/JP-Ellis/enphase-api.svg?style=social"
                alt="GitHub Stars"></a>
        </td>
    </tr>
</table></div>
<!-- markdownlint-enable no-inline-html -->

A Rust client library for interacting with Enphase solar systems via the Entrez cloud service and local Envoy gateway.

> [!NOTE]
>
> This library is in early development. It covers inverter power control, export limits, grid profiles and the device inventory. More endpoints will be added over time. **Contributions are very welcome!**

## Installation

Add this to your `Cargo.toml`:

```toml
[dependencies]
enphase-api = "2"
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
```

This library uses async/await and requires an async runtime like [tokio](https://tokio.rs/).

## Quick Start

```rust,no_run
use enphase_api::auth::Enlighten;
use enphase_api::limits::ExportLimit;
use enphase_api::types::PowerState;
use enphase_api::Envoy;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Enlighten credentials are exchanged for a token on the first request,
    // and the token is replaced before it expires.
    let envoy = Envoy::builder()
        .host("envoy.local") // or an IP address like "192.168.1.100"
        .token_provider(Enlighten::new(
            "your-email@example.com",
            "your-password",
            "your-envoy-serial",
        ))
        .build()?;

    // Switch off every inverter.
    for inverter in envoy.inverters().list().await? {
        envoy
            .inverters()
            .set_power(inverter.eid(), PowerState::Off)
            .await?;
    }

    // Cap grid export at 3.5 kW.
    envoy
        .limits()
        .set_export_limit(&ExportLimit::export(3500.0))
        .await?;

    Ok(())
}
```

`Envoy` is a cheap, cloneable handle. Each area of the gateway has an accessor: `system()`, `inverters()`, `limits()` and `grid_profile()`. Tokens come from a `TokenProvider`: `Enlighten` uses Enphase's JSON flow and `EntrezForm` uses the HTML form flow. A `FileTokenStore` keeps the token between runs.

## Current API Coverage

| Accessor         | Methods                                                                   |
| ---------------- | ------------------------------------------------------------------------- |
| `system()`       | `inventory()`                                                             |
| `inverters()`    | `list()`, `power()`, `set_power()`, `all_power()`, `set_all_power()`      |
| `limits()`       | `export_limit()`, `set_export_limit()`                                    |
| `grid_profile()` | `list()`, `select()`, `upload()`                                          |

`Envoy::get_json`, `get_text`, `send_json` and `send_text` reach endpoints that have no wrapper yet, with authentication and session handling applied.

**We welcome contributions!** If you need a specific API endpoint, please consider opening an issue or submitting a pull request.

## Home Assistant

The repository also ships a Home Assistant integration, `enphase_control`, that adds the controls Home Assistant core's `enphase_envoy` integration lacks. It complements `enphase_envoy` for telemetry and does not replace it.

To install it through [HACS](https://hacs.xyz/):

1.  In HACS, open the menu and choose **Custom repositories**.
2.  Add `https://github.com/JP-Ellis/enphase-api` with the type **Integration**.
3.  Download **Enphase Envoy Controls** and restart Home Assistant.
4.  Go to **Settings > Devices & services > Add integration** and pick **Enphase Envoy Controls**.

The integration signs in to the Envoy in one of three ways:

-   An Enphase Enlighten account. Home Assistant fetches and renews tokens itself.
-   A pasted Envoy access token.
-   A file that holds an Envoy access token.

The panel, export limit and grid profile controls need an installer token. The PV limit works with an owner token.

## Documentation

-   [API Documentation](https://docs.rs/enphase-api)
-   [Enphase Website](https://enphase.com/)
-   [Enphase Developer Portal](https://developer.enphase.com/)

## Contributing

We welcome contributions! This library is in active development and there are many API endpoints still to implement. Please see our [Contributing Guide](./CONTRIBUTING.md) for details on:

-   Setting up the development environment
-   Running tests and examples
-   Code style and formatting guidelines
-   Submitting pull requests

If you'd like to add support for additional API endpoints, please feel free to open an issue or submit a pull request!

## Testing

This library includes both unit tests and integration tests:

### Unit Tests

Unit tests run without credentials or hardware access using mock servers ([wiremock](https://github.com/LukeMathWalker/wiremock-rs)):

```bash
cargo nextest run
```

Unit tests cover:

-   Token providers and stores
-   Envoy handle: session cookie, token refresh and retry
-   Area accessors: inventory, inverters, limits and grid profiles

These tests rely on fixtures stored in the `fixtures/` directory, which contain sanitized HTTP request/response pairs. These fixtures can be recreated or updated using the script:

```bash
./scripts/generate-fixtures
# Or for a dry run without saving:
./scripts/generate-fixtures --dry-run
```

### Integration Tests

Integration tests require actual Enphase credentials and hardware access:

```bash
# Run integration tests (requires environment variables)
cargo test --test integration -- --ignored
```

Required environment variables for integration tests:

-   `ENPHASE_USERNAME` - Your Enphase account username
-   `ENPHASE_PASSWORD` - Your Enphase account password
-   `ENPHASE_GATEWAY_HOST` - Your gateway's hostname or IP address

Optional:

-   `ENPHASE_GATEWAY_SERIAL` - Your gateway's serial number; read from the gateway when unset
-   `ENPHASE_SITE_NAME` - Your site name, needed only by the Entrez form token test

`.env.example` lists every variable. With [mise](https://mise.jdx.dev/), copy it to `.env` and mise loads it automatically.

## License

This project is licensed under the MIT License - see the [LICENSE](LICENSE) file for details.

## Support

-   📚 [Documentation](https://docs.rs/enphase-api)
-   🐛 [Issue Tracker](https://github.com/JP-Ellis/enphase-api/issues)
-   💬 [Discussions](https://github.com/JP-Ellis/enphase-api/discussions)
