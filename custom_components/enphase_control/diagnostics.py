"""Diagnostics for the Enphase Envoy Controls integration."""

from __future__ import annotations

from typing import TYPE_CHECKING, Any

from homeassistant.components.diagnostics import async_redact_data
from homeassistant.const import CONF_PASSWORD, CONF_USERNAME

from .const import CONF_TOKEN

if TYPE_CHECKING:
    from homeassistant.core import HomeAssistant

    from . import EnphaseConfigEntry

TO_REDACT = {CONF_PASSWORD, CONF_TOKEN, CONF_USERNAME}


async def async_get_config_entry_diagnostics(
    hass: HomeAssistant, entry: EnphaseConfigEntry
) -> dict[str, Any]:
    """Return the entry with its secrets redacted, the device and the last snapshot."""
    coordinator = entry.runtime_data
    device = coordinator.device
    snapshot = coordinator.data
    return {
        "entry": async_redact_data(entry.data, TO_REDACT),
        "options": dict(entry.options),
        "device": {
            "serial": device.serial,
            "model": device.model,
            "firmware": device.firmware,
        },
        "snapshot": {
            "panels_on": snapshot.panels_on,
            "export_limit_enabled": snapshot.export_limit_enabled,
            "export_limit_w": snapshot.export_limit_w,
            "pv_limit_percent": snapshot.pv_limit_percent,
            "grid_profile": snapshot.grid_profile,
            "grid_profiles": (
                None if snapshot.grid_profiles is None else list(snapshot.grid_profiles)
            ),
            "permission_denied": list(snapshot.permission_denied),
            "errors": dict(snapshot.errors),
        },
    }
