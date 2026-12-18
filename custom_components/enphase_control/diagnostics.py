"""Diagnostics for the Enphase Envoy Controls integration."""

from __future__ import annotations

from typing import TYPE_CHECKING, Any

from homeassistant.components.diagnostics import REDACTED, async_redact_data
from homeassistant.const import CONF_HOST, CONF_PASSWORD, CONF_USERNAME

from .const import CONF_SERIAL, CONF_TOKEN

if TYPE_CHECKING:
    from homeassistant.core import HomeAssistant

    from . import EnphaseConfigEntry
    from .coordinator import EnphaseCoordinator

TO_REDACT = {CONF_HOST, CONF_PASSWORD, CONF_SERIAL, CONF_TOKEN, CONF_USERNAME}


async def async_get_config_entry_diagnostics(
    hass: HomeAssistant, entry: EnphaseConfigEntry
) -> dict[str, Any]:
    """
    Return the entry with its secrets redacted, the device and the last snapshot.

    The device and snapshot are omitted when the entry is not set up.
    """
    result: dict[str, Any] = {
        "entry": async_redact_data(entry.data, TO_REDACT),
        "options": dict(entry.options),
    }
    coordinator: EnphaseCoordinator | None = getattr(entry, "runtime_data", None)
    if coordinator is None:
        return result
    device = coordinator.device
    snapshot = coordinator.data
    result["device"] = {
        "serial": REDACTED,
        "model": device.model,
        "firmware": device.firmware,
    }
    result["snapshot"] = {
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
    }
    return result
