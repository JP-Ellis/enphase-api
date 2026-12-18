"""Tests for the `enphase_control` entities against a fixture Envoy."""

from __future__ import annotations

import json
import math
from typing import TYPE_CHECKING

import pytest
from homeassistant.config_entries import SOURCE_REAUTH
from homeassistant.const import CONF_HOST, STATE_UNAVAILABLE
from homeassistant.exceptions import HomeAssistantError, ServiceValidationError
from homeassistant.helpers import device_registry as dr
from homeassistant.helpers import entity_registry as er
from homeassistant.helpers import issue_registry as ir
from pytest_homeassistant_custom_component.common import MockConfigEntry
from pytest_httpserver import HTTPServer

from conftest import INVERTER_EID, make_jwt
from custom_components.enphase_control.const import (
    AUTH_TOKEN,
    CONF_AUTH_METHOD,
    CONF_EXPORT_LIMIT_MAX,
    CONF_SERIAL,
    CONF_TOKEN,
    DEFAULT_EXPORT_LIMIT_MAX,
    DOMAIN,
)

if TYPE_CHECKING:
    from homeassistant.core import HomeAssistant

    from conftest import MountEnvoy

SERIAL = "121212121212"


@pytest.fixture(autouse=True)
def _enable_custom_integrations(enable_custom_integrations: None) -> None:
    """Let Home Assistant load `custom_components/enphase_control`."""


async def _setup(hass: HomeAssistant, server: HTTPServer, jwt: str) -> MockConfigEntry:
    entry = MockConfigEntry(
        domain=DOMAIN,
        data={
            CONF_HOST: server.url_for(""),
            CONF_SERIAL: SERIAL,
            CONF_AUTH_METHOD: AUTH_TOKEN,
            CONF_TOKEN: jwt,
        },
    )
    entry.add_to_hass(hass)
    await hass.config_entries.async_setup(entry.entry_id)
    await hass.async_block_till_done()
    return entry


def _entity_id(hass: HomeAssistant, platform: str, key: str) -> str:
    entity_id = er.async_get(hass).async_get_entity_id(
        platform, DOMAIN, f"{SERIAL}_{key}"
    )
    assert entity_id is not None
    return entity_id


def _writes(server: HTTPServer) -> list[tuple[str, str, dict[str, object]]]:
    return [
        (request.method, request.path, json.loads(request.get_data()))
        for request, _ in server.log
        if request.method in {"POST", "PUT"}
    ]


@pytest.mark.parametrize(
    ("platform", "key", "service", "data", "method", "path", "field", "expected"),
    [
        pytest.param(
            "switch",
            "panels",
            "turn_off",
            {},
            "PUT",
            "/ivp/mod/553648384/mode/power",
            "arr",
            [1],
            id="panels_off",
        ),
        pytest.param(
            "number",
            "export_limit",
            "set_value",
            {"value": 1500},
            "POST",
            "/ivp/ss/dpel",
            "dynamic_pel_settings",
            1500.0,
            id="export_limit",
        ),
        pytest.param(
            "number",
            "pv_limit",
            "set_value",
            {"value": 40},
            "POST",
            "/ivp/sc/pvlimit",
            "pv_limit_pct",
            40,
            id="pv_limit",
        ),
        pytest.param(
            "select",
            "grid_profile",
            "select_option",
            {"option": "AUS_B:1.2"},
            "PUT",
            "/installer/agf/set_profile.json",
            "selected_profile",
            "AUS_B:1.2",
            id="grid_profile",
        ),
    ],
)
async def test_commands_send_requests(
    hass: HomeAssistant,
    envoy_server: HTTPServer,
    fixture_jwt: str,
    platform: str,
    key: str,
    service: str,
    data: dict[str, object],
    method: str,
    path: str,
    field: str,
    expected: object,
) -> None:
    await _setup(hass, envoy_server, fixture_jwt)
    entity_id = _entity_id(hass, platform, key)

    await hass.services.async_call(
        platform, service, {"entity_id": entity_id, **data}, blocking=True
    )

    ((sent_method, sent_path, body),) = _writes(envoy_server)
    assert (sent_method, sent_path) == (method, path)
    if field == "dynamic_pel_settings":
        assert body[field]["limit_value_W"] == expected  # type: ignore[index]
    else:
        assert body[field] == expected


@pytest.mark.parametrize(
    "value",
    [
        pytest.param(-1, id="below-min"),
        pytest.param(DEFAULT_EXPORT_LIMIT_MAX + 1, id="above-max"),
        pytest.param(math.nan, id="nan"),
        pytest.param(math.inf, id="inf"),
    ],
)
async def test_export_limit_out_of_range_rejected(
    hass: HomeAssistant,
    envoy_server: HTTPServer,
    fixture_jwt: str,
    value: float,
) -> None:
    await _setup(hass, envoy_server, fixture_jwt)
    entity_id = _entity_id(hass, "number", "export_limit")

    with pytest.raises(ServiceValidationError):
        await hass.services.async_call(
            "number",
            "set_value",
            {"entity_id": entity_id, "value": value},
            blocking=True,
        )

    assert _writes(envoy_server) == []


async def test_failed_command_refreshes(
    hass: HomeAssistant,
    httpserver: HTTPServer,
    mount_envoy: MountEnvoy,
    fixture_jwt: str,
) -> None:
    httpserver.expect_request("/ivp/sc/pvlimit", method="POST").respond_with_data(
        "", status=500
    )
    server = mount_envoy()
    await _setup(hass, server, fixture_jwt)
    entity_id = _entity_id(hass, "number", "pv_limit")
    server.clear_log()

    with pytest.raises(HomeAssistantError):
        await hass.services.async_call(
            "number",
            "set_value",
            {"entity_id": entity_id, "value": 40},
            blocking=True,
        )
    await hass.async_block_till_done()

    methods = [
        request.method for request, _ in server.log if request.path == "/ivp/sc/pvlimit"
    ]
    assert methods[methods.index("POST") + 1 :] == ["GET"]


async def test_grid_profile_keeps_unlisted_selection(
    hass: HomeAssistant,
    httpserver: HTTPServer,
    mount_envoy: MountEnvoy,
    fixture_jwt: str,
) -> None:
    httpserver.expect_request("/installer/agf/index.json").respond_with_json(
        {
            "selected_profile_id": "unlisted-uuid",
            "profiles": [{"profile_id": "AUS_A:1.2"}, {"profile_id": "AUS_B:1.2"}],
        }
    )
    await _setup(hass, mount_envoy(), fixture_jwt)

    state = hass.states.get(_entity_id(hass, "select", "grid_profile"))

    assert state is not None
    assert state.state == "unlisted-uuid"
    assert state.attributes["options"] == ["AUS_A:1.2", "AUS_B:1.2", "unlisted-uuid"]


async def test_export_limit_max_follows_options(
    hass: HomeAssistant,
    envoy_server: HTTPServer,
    fixture_jwt: str,
) -> None:
    entry = MockConfigEntry(
        domain=DOMAIN,
        data={
            CONF_HOST: envoy_server.url_for(""),
            CONF_SERIAL: SERIAL,
            CONF_AUTH_METHOD: AUTH_TOKEN,
            CONF_TOKEN: fixture_jwt,
        },
        options={CONF_EXPORT_LIMIT_MAX: 8000},
    )
    entry.add_to_hass(hass)
    await hass.config_entries.async_setup(entry.entry_id)
    await hass.async_block_till_done()

    state = hass.states.get(_entity_id(hass, "number", "export_limit"))
    assert state is not None
    assert state.attributes["max"] == 8000


async def test_owner_token_raises_repair_not_reauth(
    hass: HomeAssistant,
    mount_envoy: MountEnvoy,
) -> None:
    server = mount_envoy(
        status={
            f"/ivp/mod/{INVERTER_EID}/mode/power": 401,
            "/ivp/ss/dpel": 401,
            "/installer/agf/index.json": 403,
        }
    )
    entry = await _setup(hass, server, make_jwt("owner"))

    for platform, key in [
        ("switch", "panels"),
        ("number", "export_limit"),
        ("select", "grid_profile"),
    ]:
        state = hass.states.get(_entity_id(hass, platform, key))
        assert state is not None
        assert state.state == STATE_UNAVAILABLE
    pv_state = hass.states.get(_entity_id(hass, "number", "pv_limit"))
    assert pv_state is not None
    assert pv_state.state == "100"
    issues = [
        issue_id for domain, issue_id in ir.async_get(hass).issues if domain == DOMAIN
    ]
    assert issues == [f"installer_token_{entry.entry_id}"]
    assert not [
        flow
        for flow in hass.config_entries.flow.async_progress()
        if flow["context"]["source"] == SOURCE_REAUTH
    ]


async def test_entities_join_enphase_envoy_device(
    hass: HomeAssistant,
    envoy_server: HTTPServer,
    fixture_jwt: str,
) -> None:
    entry = MockConfigEntry(
        domain=DOMAIN,
        data={
            CONF_HOST: envoy_server.url_for(""),
            CONF_SERIAL: SERIAL,
            CONF_AUTH_METHOD: AUTH_TOKEN,
            CONF_TOKEN: fixture_jwt,
        },
    )
    entry.add_to_hass(hass)
    device = dr.async_get(hass).async_get_or_create(
        config_entry_id=entry.entry_id,
        identifiers={("enphase_envoy", SERIAL)},
    )
    await hass.config_entries.async_setup(entry.entry_id)
    await hass.async_block_till_done()

    registry = er.async_get(hass)
    entities = er.async_entries_for_config_entry(registry, entry.entry_id)
    assert len(entities) == 4
    assert {e.device_id for e in entities} == {device.id}
