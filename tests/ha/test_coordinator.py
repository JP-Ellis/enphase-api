"""Tests for the `enphase_control` coordinator against a fixture Envoy."""

from __future__ import annotations

from typing import TYPE_CHECKING
from unittest.mock import patch

import pytest
from homeassistant.config_entries import ConfigEntryState
from homeassistant.const import CONF_HOST
from homeassistant.helpers import issue_registry as ir
from pytest_homeassistant_custom_component.common import MockConfigEntry
from pytest_httpserver import HTTPServer

from conftest import make_jwt, mount_envoy_routes
from custom_components.enphase_control.const import (
    AUTH_TOKEN,
    CONF_AUTH_METHOD,
    CONF_SERIAL,
    CONF_TOKEN,
    DOMAIN,
)

if TYPE_CHECKING:
    from homeassistant.core import HomeAssistant

    from conftest import MountEnvoy


@pytest.fixture(autouse=True)
def _enable_custom_integrations(enable_custom_integrations: None) -> None:
    """Let Home Assistant load `custom_components/enphase_control`."""


async def _setup(hass: HomeAssistant, server: HTTPServer, jwt: str) -> MockConfigEntry:
    entry = MockConfigEntry(
        domain=DOMAIN,
        data={
            CONF_HOST: server.url_for(""),
            CONF_SERIAL: "121212121212",
            CONF_AUTH_METHOD: AUTH_TOKEN,
            CONF_TOKEN: jwt,
        },
    )
    entry.add_to_hass(hass)
    await hass.config_entries.async_setup(entry.entry_id)
    await hass.async_block_till_done()
    return entry


async def test_coordinator_recovers_after_outage(
    hass: HomeAssistant, socket_enabled: None, fixture_jwt: str
) -> None:
    # A server of the test's own, so that stopping and restarting it on the same
    # port joins its serving thread inside the test.
    server = HTTPServer(host="127.0.0.1", port=0)
    mount_envoy_routes(server)
    server.start()
    try:
        entry = await _setup(hass, server, fixture_jwt)
        coordinator = entry.runtime_data
        assert entry.state is ConfigEntryState.LOADED
        assert coordinator.last_update_success is True
        assert coordinator.device.serial == "121212121212"

        server.stop()
        await coordinator.async_refresh()
        assert coordinator.last_update_success is False

        server = HTTPServer(host="127.0.0.1", port=server.port)
        mount_envoy_routes(server)
        server.start()
        await coordinator.async_refresh()
        assert coordinator.last_update_success is True
    finally:
        if server.is_running():
            server.stop()


async def test_auth_failure_starts_reauth(
    hass: HomeAssistant,
    mount_envoy: MountEnvoy,
    fixture_jwt: str,
) -> None:
    server = mount_envoy()
    entry = await _setup(hass, server, fixture_jwt)
    server.clear()
    mount_envoy(default_status=401)

    # The reauth step arrives with the reauth flow, so observe the request for it.
    with patch.object(
        MockConfigEntry, "async_start_reauth_if_available"
    ) as start_reauth:
        await entry.runtime_data.async_refresh()

    start_reauth.assert_called_once()


@pytest.mark.parametrize(
    ("role", "issue_expected"),
    [
        pytest.param("owner", True, id="owner-token"),
        pytest.param("installer", False, id="installer-token"),
    ],
)
async def test_installer_token_issue(
    hass: HomeAssistant,
    mount_envoy: MountEnvoy,
    role: str,
    issue_expected: bool,
) -> None:
    # The Envoy answers 403 on the installer-only paths for an owner token.
    status = (
        {"/ivp/ss/dpel": 403, "/installer/agf/index.json": 403}
        if role == "owner"
        else None
    )
    server = mount_envoy(status=status)
    entry = await _setup(hass, server, make_jwt(role))

    issue = ir.async_get(hass).async_get_issue(
        DOMAIN, f"installer_token_{entry.entry_id}"
    )
    assert (issue is not None) is issue_expected
