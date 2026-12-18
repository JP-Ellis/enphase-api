"""Tests for the `enphase_control` native binding against a fixture Envoy."""

from __future__ import annotations

import json
from collections.abc import Awaitable, Callable
from pathlib import Path
from typing import TYPE_CHECKING

import pytest
from pytest_httpserver import HTTPServer

from enphase_control import (
    Auth,
    AuthenticationError,
    ConnectionError,
    Controller,
    EnphaseError,
    InvalidInputError,
)

from conftest import make_jwt

if TYPE_CHECKING:
    from conftest import MountEnvoy

# An address that refuses connections.
UNREACHABLE = "http://127.0.0.1:1"
# The `ctrl_eid` of the one inverter in the `mod-devlist` fixture.
INVERTER_EID = 553_648_384


async def test_snapshot_round_trip(envoy_server: HTTPServer, fixture_jwt: str) -> None:
    controller = await Controller.connect(
        envoy_server.url_for(""), Auth.token(fixture_jwt)
    )

    snapshot = await controller.snapshot()

    assert snapshot.panels_on is True
    assert snapshot.export_limit_enabled is False
    assert snapshot.export_limit_w is None
    assert snapshot.pv_limit_percent == 100
    assert snapshot.grid_profile == "AUS_A:1.2"
    assert snapshot.grid_profiles == ["AUS_A:1.2", "AUS_B:1.2"]
    assert snapshot.permission_denied == []
    assert snapshot.errors == {}


async def test_set_panels_sends_put_per_inverter(
    envoy_server: HTTPServer,
    fixture_jwt: str,
) -> None:
    controller = await Controller.connect(
        envoy_server.url_for(""), Auth.token(fixture_jwt)
    )

    await controller.set_panels(False)

    puts = [
        request for request, _response in envoy_server.log if request.method == "PUT"
    ]
    assert [request.path for request in puts] == [f"/ivp/mod/{INVERTER_EID}/mode/power"]
    assert [json.loads(request.get_data())["arr"] for request in puts] == [[1]]


async def test_snapshot_marks_role_refused_fields(
    mount_envoy: MountEnvoy,
    fixture_jwt: str,
) -> None:
    server = mount_envoy(
        status={"/ivp/mod": 401, "/ivp/ss/dpel": 401, "/installer/agf/index.json": 403},
    )
    controller = await Controller.connect(server.url_for(""), Auth.token(fixture_jwt))

    snapshot = await controller.snapshot()

    assert snapshot.permission_denied == ["panels", "export_limit", "grid_profile"]
    assert set(snapshot.errors) == {"panels", "export_limit", "grid_profile"}
    assert snapshot.pv_limit_percent == 100
    assert (
        snapshot.panels_on,
        snapshot.export_limit_enabled,
        snapshot.export_limit_w,
        snapshot.grid_profile,
        snapshot.grid_profiles,
    ) == (None, None, None, None, None)


def _token_auth(_tmp_path: Path, jwt: str) -> Auth:
    return Auth.token(jwt)


def _token_file_auth(tmp_path: Path, jwt: str) -> Auth:
    path = tmp_path / "token.jwt"
    path.write_text(f"{jwt}\n")
    return Auth.token_file(str(path))


def _enlighten_auth(_tmp_path: Path, _jwt: str) -> Auth:
    return Auth.enlighten("user@example.com", "password", "121212121212")


@pytest.mark.parametrize(
    ("make_auth", "expected"),
    [
        pytest.param(_token_auth, "owner", id="token"),
        pytest.param(_token_file_auth, "owner", id="token-file"),
        pytest.param(_enlighten_auth, None, id="enlighten"),
    ],
)
async def test_auth_role(
    tmp_path: Path,
    make_auth: Callable[[Path, str], Auth],
    expected: str | None,
) -> None:
    auth = make_auth(tmp_path, make_jwt(role="owner"))

    assert await auth.role() == expected


async def _snapshot(controller: Controller) -> None:
    await controller.snapshot()


async def _negative_export_limit(controller: Controller) -> None:
    await controller.set_export_limit(-1)


@pytest.mark.parametrize(
    ("status", "action", "exc"),
    [
        pytest.param(401, _snapshot, AuthenticationError, id="all-401-snapshot"),
        pytest.param(None, _snapshot, ConnectionError, id="unreachable-snapshot"),
        pytest.param(
            200, _negative_export_limit, InvalidInputError, id="negative-export-limit"
        ),
    ],
)
async def test_errors_map_to_exceptions(
    mount_envoy: MountEnvoy,
    fixture_jwt: str,
    status: int | None,
    action: Callable[[Controller], Awaitable[None]],
    exc: type[EnphaseError],
) -> None:
    if status is None:
        host = UNREACHABLE
    else:
        server = mount_envoy(default_status=None if status == 200 else status)
        host = server.url_for("")
    controller = await Controller.connect(host, Auth.token(fixture_jwt))

    with pytest.raises(exc):
        await action(controller)
