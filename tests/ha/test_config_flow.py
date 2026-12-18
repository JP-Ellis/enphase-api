"""Tests for the `enphase_control` config flow against a fixture Envoy."""

from __future__ import annotations

from collections.abc import Mapping
from pathlib import Path
from typing import TYPE_CHECKING
from unittest.mock import patch

import pytest
from homeassistant import config_entries
from homeassistant.const import CONF_HOST, CONF_TOKEN
from homeassistant.data_entry_flow import FlowResultType, InvalidData
from pytest_homeassistant_custom_component.common import MockConfigEntry

from conftest import INVERTER_EID, load_fixture, make_jwt
from custom_components.enphase_control.const import (
    CONF_AUTH_METHOD,
    CONF_EXPORT_LIMIT_MAX,
    CONF_POLL_INTERVAL,
    CONF_SERIAL,
    CONF_TOKEN_FILE,
    DOMAIN,
)

if TYPE_CHECKING:
    from homeassistant.core import HomeAssistant
    from pytest_httpserver import HTTPServer

    from conftest import MountEnvoy

# An address that refuses connections.
UNREACHABLE = "http://127.0.0.1:1"
SERIAL = "121212121212"


@pytest.fixture(autouse=True)
def _enable_custom_integrations(enable_custom_integrations: None) -> None:
    """Let Home Assistant load `custom_components/enphase_control`."""


async def _start(hass: HomeAssistant, host: str) -> dict:
    result = await hass.config_entries.flow.async_init(
        DOMAIN, context={"source": config_entries.SOURCE_USER}
    )
    return await hass.config_entries.flow.async_configure(
        result["flow_id"], {CONF_HOST: host}
    )


async def _choose(hass: HomeAssistant, flow_id: str, method: str) -> dict:
    return await hass.config_entries.flow.async_configure(
        flow_id, {"next_step_id": method}
    )


@pytest.mark.parametrize(
    ("method", "field"),
    [
        pytest.param("token", CONF_TOKEN, id="token"),
        pytest.param("token_file", CONF_TOKEN_FILE, id="token_file"),
    ],
)
async def test_user_flow_creates_entry(
    hass: HomeAssistant,
    envoy_server: HTTPServer,
    fixture_jwt: str,
    tmp_path: Path,
    method: str,
    field: str,
) -> None:
    host = envoy_server.url_for("")
    if method == "token":
        secret = fixture_jwt
    else:
        token_file = tmp_path / "envoy.token"
        token_file.write_text(fixture_jwt)
        secret = str(token_file)

    result = await _start(hass, host)
    assert result["type"] is FlowResultType.MENU
    result = await _choose(hass, result["flow_id"], method)
    assert result["step_id"] == method
    result = await hass.config_entries.flow.async_configure(
        result["flow_id"], {field: secret}
    )

    assert result["type"] is FlowResultType.CREATE_ENTRY
    assert result["title"] == f"Envoy {SERIAL}"
    assert result["data"] == {
        CONF_HOST: host,
        CONF_SERIAL: SERIAL,
        CONF_AUTH_METHOD: method,
        field: secret,
    }
    assert result["result"].unique_id == SERIAL


async def test_enlighten_step_asks_for_credentials(
    hass: HomeAssistant, envoy_server: HTTPServer
) -> None:
    result = await _start(hass, envoy_server.url_for(""))
    result = await _choose(hass, result["flow_id"], "enlighten")
    assert result["step_id"] == "enlighten"
    assert set(result["data_schema"].schema) == {"username", "password"}


async def test_user_step_cannot_connect(hass: HomeAssistant) -> None:
    result = await _start(hass, UNREACHABLE)

    assert result["type"] is FlowResultType.FORM
    assert result["step_id"] == "user"
    assert result["errors"] == {"base": "cannot_connect"}


async def test_invalid_auth(
    hass: HomeAssistant,
    httpserver: HTTPServer,
    mount_envoy: MountEnvoy,
    fixture_jwt: str,
) -> None:
    status, body = load_fixture("info")
    httpserver.expect_request("/info").respond_with_data(body, status=status)
    mount_envoy(default_status=401)

    result = await _start(hass, httpserver.url_for(""))
    result = await _choose(hass, result["flow_id"], "token")
    result = await hass.config_entries.flow.async_configure(
        result["flow_id"], {CONF_TOKEN: fixture_jwt}
    )

    assert result["type"] is FlowResultType.FORM
    assert result["errors"] == {"base": "invalid_auth"}


async def test_invalid_token_file(
    hass: HomeAssistant, envoy_server: HTTPServer, tmp_path: Path
) -> None:
    result = await _start(hass, envoy_server.url_for(""))
    result = await _choose(hass, result["flow_id"], "token_file")
    result = await hass.config_entries.flow.async_configure(
        result["flow_id"], {CONF_TOKEN_FILE: str(tmp_path / "missing.token")}
    )

    assert result["type"] is FlowResultType.FORM
    assert result["errors"] == {"base": "invalid_token_file"}


async def test_duplicate_serial_aborts(
    hass: HomeAssistant, envoy_server: HTTPServer
) -> None:
    MockConfigEntry(domain=DOMAIN, unique_id=SERIAL).add_to_hass(hass)

    result = await _start(hass, envoy_server.url_for(""))

    assert result["type"] is FlowResultType.ABORT
    assert result["reason"] == "already_configured"


@pytest.mark.parametrize(
    ("role", "status"),
    [
        pytest.param("owner", None, id="owner-role"),
        pytest.param(
            "installer",
            {
                f"/ivp/mod/{INVERTER_EID}/mode/power": 401,
                "/ivp/ss/dpel": 401,
                "/installer/agf/index.json": 403,
            },
            id="installer-role-refused",
        ),
    ],
)
async def test_limited_token_requires_confirmation(
    hass: HomeAssistant,
    mount_envoy: MountEnvoy,
    role: str,
    status: Mapping[str, int] | None,
) -> None:
    jwt = make_jwt(role=role)
    server = mount_envoy(status=status)

    result = await _start(hass, server.url_for(""))
    result = await _choose(hass, result["flow_id"], "token")
    result = await hass.config_entries.flow.async_configure(
        result["flow_id"], {CONF_TOKEN: jwt}
    )
    assert result["type"] is FlowResultType.FORM
    assert result["step_id"] == "owner_token"

    result = await hass.config_entries.flow.async_configure(result["flow_id"], {})

    assert result["type"] is FlowResultType.CREATE_ENTRY
    assert result["data"][CONF_TOKEN] == jwt


async def test_remove_entry_deletes_token_file(
    hass: HomeAssistant, envoy_server: HTTPServer, fixture_jwt: str
) -> None:
    entry = MockConfigEntry(
        domain=DOMAIN,
        unique_id=SERIAL,
        data={
            CONF_HOST: envoy_server.url_for(""),
            CONF_SERIAL: SERIAL,
            CONF_AUTH_METHOD: "token",
            CONF_TOKEN: fixture_jwt,
        },
    )
    entry.add_to_hass(hass)
    token_path = Path(hass.config.path(".storage", f"{DOMAIN}.{entry.entry_id}.token"))
    token_path.parent.mkdir(parents=True, exist_ok=True)
    token_path.write_text(fixture_jwt)

    await hass.config_entries.async_remove(entry.entry_id)

    assert not token_path.exists()


async def _reauth(hass: HomeAssistant, host: str, old_jwt: str) -> MockConfigEntry:
    entry = MockConfigEntry(
        domain=DOMAIN,
        unique_id=SERIAL,
        data={
            CONF_HOST: host,
            CONF_SERIAL: SERIAL,
            CONF_AUTH_METHOD: "token",
            CONF_TOKEN: old_jwt,
        },
    )
    entry.add_to_hass(hass)
    return entry


async def test_reauth_updates_token(
    hass: HomeAssistant, envoy_server: HTTPServer, fixture_jwt: str
) -> None:
    entry = await _reauth(hass, envoy_server.url_for(""), make_jwt(exp=1))
    new_jwt = make_jwt(aud=SERIAL)

    result = await entry.start_reauth_flow(hass)
    assert result["type"] is FlowResultType.FORM
    assert result["step_id"] == "reauth_token"

    with patch.object(
        hass.config_entries, "async_reload", wraps=hass.config_entries.async_reload
    ) as reload:
        result = await hass.config_entries.flow.async_configure(
            result["flow_id"], {CONF_TOKEN: new_jwt}
        )
        await hass.async_block_till_done()

    assert result["type"] is FlowResultType.ABORT
    assert result["reason"] == "reauth_successful"
    assert entry.data[CONF_TOKEN] == new_jwt
    reload.assert_called_once_with(entry.entry_id)


async def test_reauth_rejects_invalid_token(
    hass: HomeAssistant,
    httpserver: HTTPServer,
    mount_envoy: MountEnvoy,
    fixture_jwt: str,
) -> None:
    mount_envoy(default_status=401)
    entry = await _reauth(hass, httpserver.url_for(""), fixture_jwt)

    result = await entry.start_reauth_flow(hass)
    result = await hass.config_entries.flow.async_configure(
        result["flow_id"], {CONF_TOKEN: fixture_jwt}
    )

    assert result["type"] is FlowResultType.FORM
    assert result["errors"] == {"base": "invalid_auth"}


async def test_reauth_aborts_for_a_different_gateway(
    hass: HomeAssistant, envoy_server: HTTPServer, fixture_jwt: str
) -> None:
    entry = await _reauth(hass, envoy_server.url_for(""), fixture_jwt)
    hass.config_entries.async_update_entry(entry, unique_id="999999999999")

    result = await entry.start_reauth_flow(hass)
    result = await hass.config_entries.flow.async_configure(
        result["flow_id"], {CONF_TOKEN: fixture_jwt}
    )

    assert result["type"] is FlowResultType.ABORT
    assert result["reason"] == "unique_id_mismatch"


async def test_options_flow_saves_values(
    hass: HomeAssistant, envoy_server: HTTPServer, fixture_jwt: str
) -> None:
    entry = await _reauth(hass, envoy_server.url_for(""), fixture_jwt)

    result = await hass.config_entries.options.async_init(entry.entry_id)
    result = await hass.config_entries.options.async_configure(
        result["flow_id"], {CONF_POLL_INTERVAL: 60, CONF_EXPORT_LIMIT_MAX: 3000}
    )

    assert result["type"] is FlowResultType.CREATE_ENTRY
    assert entry.options == {CONF_POLL_INTERVAL: 60, CONF_EXPORT_LIMIT_MAX: 3000}


@pytest.mark.parametrize(
    "values",
    [
        pytest.param(
            {CONF_POLL_INTERVAL: 5, CONF_EXPORT_LIMIT_MAX: 5000}, id="interval"
        ),
        pytest.param({CONF_POLL_INTERVAL: 30, CONF_EXPORT_LIMIT_MAX: 0}, id="limit"),
    ],
)
async def test_options_flow_rejects_out_of_range(
    hass: HomeAssistant,
    envoy_server: HTTPServer,
    fixture_jwt: str,
    values: dict[str, int],
) -> None:
    entry = await _reauth(hass, envoy_server.url_for(""), fixture_jwt)

    result = await hass.config_entries.options.async_init(entry.entry_id)
    with pytest.raises(InvalidData):
        await hass.config_entries.options.async_configure(result["flow_id"], values)


async def test_reauth_new_token_reaches_the_envoy_after_one_reload(
    hass: HomeAssistant,
    envoy_server: HTTPServer,
) -> None:
    old_jwt = make_jwt()
    new_jwt = make_jwt(aud=SERIAL)
    entry = await _reauth(hass, envoy_server.url_for(""), old_jwt)
    await hass.config_entries.async_setup(entry.entry_id)
    await hass.async_block_till_done()
    store = Path(hass.config.path(".storage", f"{DOMAIN}.{entry.entry_id}.token"))
    assert not store.exists()
    envoy_server.log.clear()

    result = await entry.start_reauth_flow(hass)
    with patch.object(
        hass.config_entries, "async_reload", wraps=hass.config_entries.async_reload
    ) as reload:
        await hass.config_entries.flow.async_configure(
            result["flow_id"], {CONF_TOKEN: new_jwt}
        )
        await hass.async_block_till_done()

    assert reload.call_count == 1
    assert not store.exists()
    auth = [str(req.headers) + str(req.cookies) for req, _ in envoy_server.log]
    assert any(new_jwt in line for line in auth)
    assert not any(old_jwt in line for line in auth[-1:])
