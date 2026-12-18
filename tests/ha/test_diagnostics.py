"""Tests for the `enphase_control` diagnostics."""

from __future__ import annotations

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
    from pytest_httpserver import HTTPServer


@pytest.fixture(autouse=True)
def _enable_custom_integrations(enable_custom_integrations: None) -> None:
    """Let Home Assistant load `custom_components/enphase_control`."""


async def test_diagnostics_redacts_token(
    hass: HomeAssistant, envoy_server: HTTPServer, fixture_jwt: str
) -> None:
    entry = MockConfigEntry(
        domain=DOMAIN,
        data={
            CONF_HOST: envoy_server.url_for(""),
            CONF_SERIAL: "121212121212",
            CONF_AUTH_METHOD: AUTH_TOKEN,
            CONF_TOKEN: fixture_jwt,
        },
    )
    entry.add_to_hass(hass)
    await hass.config_entries.async_setup(entry.entry_id)
    await hass.async_block_till_done()

    result = await async_get_config_entry_diagnostics(hass, entry)

    assert result["entry"][CONF_TOKEN] == "**REDACTED**"
    assert result["entry"][CONF_HOST] == envoy_server.url_for("")
    assert result["device"]["serial"] == "121212121212"
    assert fixture_jwt not in str(result)
    assert set(result["snapshot"]) >= {"panels_on", "grid_profile", "errors"}
