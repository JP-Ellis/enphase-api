"""Shared pytest configuration for the Home Assistant integration tests."""

from __future__ import annotations

import base64
import json
from collections.abc import Mapping
from pathlib import Path
from typing import Protocol

import pytest
from pytest_httpserver import HTTPServer

pytest_plugins = ["pytest_homeassistant_custom_component"]

FIXTURES = Path(__file__).parents[2] / "fixtures" / "envoy"

# Expiry of tokens that stay valid for every test run (2100-01-01).
FAR_FUTURE = 4_102_444_800

# The `ctrl_eid` of the one inverter in the `mod-devlist` fixture.
INVERTER_EID = 553_648_384

# Every endpoint the snapshot and the setters touch: (method, path) to fixture.
ENVOY_ROUTES: Mapping[tuple[str, str], str] = {
    ("GET", "/auth/check_jwt"): "authenticate-valid",
    ("GET", "/info"): "info",
    ("GET", "/ivp/mod"): "mod-devlist",
    ("GET", f"/ivp/mod/{INVERTER_EID}/mode/power"): "get-power",
    ("PUT", f"/ivp/mod/{INVERTER_EID}/mode/power"): "set-power-on",
    ("GET", "/ivp/ss/dpel"): "dpel-get",
    ("POST", "/ivp/ss/dpel"): "dpel-set",
    ("GET", "/ivp/sc/pvlimit"): "pvlimit",
    ("POST", "/ivp/sc/pvlimit"): "pvlimit",
    ("GET", "/installer/agf/index.json"): "agf-index",
    ("PUT", "/installer/agf/set_profile.json"): "agf-set-profile",
}


# MARK: Tokens


def _b64url(data: bytes) -> str:
    return base64.urlsafe_b64encode(data).rstrip(b"=").decode()


def make_jwt(
    role: str = "installer",
    exp: int = FAR_FUTURE,
    aud: str | None = None,
) -> str:
    """
    Build an unsigned Envoy JWT.

    The gateway verifies signatures; the client only reads the claims.

    Args:
        role:
            The `enphaseUser` claim, such as `installer` or `owner`.

        exp:
            Expiry in seconds since the unix epoch.

        aud:
            The serial number the token was minted for, if any.

    Returns:
        A `header.payload.signature` token.
    """
    header = _b64url(json.dumps({"alg": "ES256", "typ": "JWT"}).encode())
    claims: dict[str, object] = {"exp": exp, "enphaseUser": role}
    if aud is not None:
        claims["aud"] = aud
    payload = _b64url(json.dumps(claims).encode())
    return f"{header}.{payload}.{_b64url(b'signature')}"


@pytest.fixture
def fixture_jwt() -> str:
    """An installer token that does not expire during the tests."""
    return make_jwt()


# MARK: Envoy server


@pytest.fixture
def httpserver(socket_enabled: None, make_httpserver: HTTPServer) -> HTTPServer:
    """
    The pytest-httpserver server, with sockets enabled for the test.

    The Home Assistant plugin blocks Python sockets in every test, and the
    server opens and accepts them.
    """
    make_httpserver.clear()
    return make_httpserver


def load_fixture(name: str) -> tuple[int, str]:
    """
    Read a `fixtures/envoy` capture.

    Args:
        name:
            The fixture's file name without `.json`.

    Returns:
        The captured status code and body.
    """
    capture = json.loads((FIXTURES / f"{name}.json").read_text())
    return capture["status_code"], capture["body"]


def mount_envoy_routes(
    httpserver: HTTPServer,
    status: Mapping[str, int] | None = None,
    default_status: int | None = None,
) -> None:
    """
    Serve every route in `ENVOY_ROUTES` from its fixture.

    Handlers registered before this call take precedence, so a test can
    override one route by registering it first.

    Args:
        httpserver:
            The server to mount the routes on.

        status:
            A status per path that replaces the fixture's response, for every
            method on that path.

        default_status:
            A status that replaces the fixture's response on every other path.
    """
    overrides = status or {}
    for (method, path), name in ENVOY_ROUTES.items():
        code = overrides.get(path, default_status)
        if code is None:
            code, body = load_fixture(name)
        else:
            body = ""
        httpserver.expect_request(path, method=method).respond_with_data(
            body,
            status=code,
        )


class MountEnvoy(Protocol):
    """Mount the Envoy routes on the test's server, as `mount_envoy_routes`."""

    def __call__(
        self,
        status: Mapping[str, int] | None = None,
        default_status: int | None = None,
    ) -> HTTPServer: ...


@pytest.fixture
def mount_envoy(httpserver: HTTPServer) -> MountEnvoy:
    """Mount the Envoy routes on `httpserver` with chosen statuses."""

    def mount(
        status: Mapping[str, int] | None = None,
        default_status: int | None = None,
    ) -> HTTPServer:
        mount_envoy_routes(httpserver, status, default_status)
        return httpserver

    return mount


@pytest.fixture
def envoy_server(mount_envoy: MountEnvoy) -> HTTPServer:
    """The pytest-httpserver server answering every Envoy route from fixtures."""
    return mount_envoy()
