"""Tests for the `enphase_control` diagnostics."""

from __future__ import annotations

from collections.abc import Mapping
from typing import TYPE_CHECKING

import pytest
from homeassistant.const import CONF_HOST
from pytest_homeassistant_custom_component.common import MockConfigEntry

from custom_components.enphase_control.const import (
    AUTH_TOKEN,
    CONF_AUTH_METHOD,
    CONF_SERIAL,
    CONF_TOKEN,
    DOMAIN,
)
from custom_components.enphase_control.diagnostics import (
    async_get_config_entry_diagnostics,
)

if TYPE_CHECKING:
    from homeassistant.core import HomeAssistant

    from conftest import MountEnvoy

SERIAL = "121212121212"


@pytest.fixture(autouse=True)
def _enable_custom_integrations(enable_custom_integrations: None) -> None:
    """Let Home Assistant load `custom_components/enphase_control`."""


@pytest.mark.parametrize(
    ("status", "loaded"),
    [
        pytest.param(None, True, id="loaded"),
        pytest.param({"/info": 500}, False, id="setup-failed"),
    ],
)
async def test_diagnostics_redacts_identity(
    hass: HomeAssistant,
    mount_envoy: MountEnvoy,
    fixture_jwt: str,
    status: Mapping[str, int] | None,
    loaded: bool,
) -> None:
    server = mount_envoy(status=status)
    host = server.url_for("")
    entry = MockConfigEntry(
        domain=DOMAIN,
        data={
            CONF_HOST: host,
            CONF_SERIAL: SERIAL,
            CONF_AUTH_METHOD: AUTH_TOKEN,
            CONF_TOKEN: fixture_jwt,
        },
    )
    entry.add_to_hass(hass)
    await hass.config_entries.async_setup(entry.entry_id)
    await hass.async_block_till_done()

    result = await async_get_config_entry_diagnostics(hass, entry)

    for secret in (fixture_jwt, host, SERIAL):
        assert secret not in str(result)
    assert ("snapshot" in result) is loaded
    if loaded:
        assert set(result["snapshot"]) >= {"panels_on", "grid_profile", "errors"}
