"""The Enphase Envoy Controls integration."""

from __future__ import annotations

from pathlib import Path

from enphase_control import Auth, AuthenticationError, Controller, EnphaseError
from homeassistant.config_entries import ConfigEntry
from homeassistant.const import CONF_HOST, CONF_PASSWORD, CONF_USERNAME, Platform
from homeassistant.core import HomeAssistant
from homeassistant.exceptions import ConfigEntryAuthFailed, ConfigEntryNotReady
from homeassistant.helpers import issue_registry as ir

from .const import (
    AUTH_ENLIGHTEN,
    AUTH_TOKEN,
    CONF_AUTH_METHOD,
    CONF_SERIAL,
    CONF_TOKEN,
    CONF_TOKEN_FILE,
    DOMAIN,
)
from .coordinator import EnphaseCoordinator, installer_token_issue_id

PLATFORMS = [Platform.SWITCH, Platform.NUMBER, Platform.SELECT]

type EnphaseConfigEntry = ConfigEntry[EnphaseCoordinator]


def token_path(hass: HomeAssistant, entry_id: str) -> str:
    """The file where an entry's Enlighten tokens are persisted."""
    return hass.config.path(".storage", f"{DOMAIN}.{entry_id}.token")


def build_auth(data: dict[str, str]) -> Auth:
    """
    Build the `Auth` described by a config entry's data.

    Args:
        data:
            The entry data, holding `CONF_AUTH_METHOD` and that method's fields.

    Returns:
        The authentication for the gateway.
    """
    method = data[CONF_AUTH_METHOD]
    if method == AUTH_ENLIGHTEN:
        return Auth.enlighten(
            data[CONF_USERNAME], data[CONF_PASSWORD], data[CONF_SERIAL]
        )
    if method == AUTH_TOKEN:
        return Auth.token(data[CONF_TOKEN])
    return Auth.token_file(data[CONF_TOKEN_FILE])


async def build_controller(hass: HomeAssistant, entry: ConfigEntry) -> Controller:
    """
    Build the controller of a configured entry.

    Args:
        hass:
            The Home Assistant instance.

        entry:
            The config entry holding the host and credentials.

    Returns:
        A controller that persists Enlighten tokens in the entry's token file.
    """
    store = (
        token_path(hass, entry.entry_id)
        if entry.data[CONF_AUTH_METHOD] == AUTH_ENLIGHTEN
        else None
    )
    return await Controller.connect(
        entry.data[CONF_HOST], build_auth(dict(entry.data)), store
    )


async def async_remove_token_file(hass: HomeAssistant, entry_id: str) -> None:
    """Delete an entry's cached tokens without blocking the event loop."""
    path = Path(token_path(hass, entry_id))
    await hass.async_add_executor_job(lambda: path.unlink(missing_ok=True))


async def async_setup_entry(hass: HomeAssistant, entry: EnphaseConfigEntry) -> bool:
    """
    Set up an Envoy from a config entry.

    The identity is read without credentials, so that a refused or expired
    token surfaces from the first refresh as a reauth.
    """
    try:
        identity = await Controller.connect(entry.data[CONF_HOST])
        device = await identity.device_info()
        controller = await build_controller(hass, entry)
    except AuthenticationError as error:
        raise ConfigEntryAuthFailed(str(error)) from error
    except EnphaseError as error:
        msg = f"Cannot set up the Envoy: {error}"
        raise ConfigEntryNotReady(msg) from error
    coordinator = EnphaseCoordinator(hass, entry, controller, device)
    await coordinator.async_config_entry_first_refresh()
    entry.runtime_data = coordinator
    entry.async_on_unload(entry.add_update_listener(_async_reload_on_options))
    await hass.config_entries.async_forward_entry_setups(entry, PLATFORMS)
    return True


async def _async_reload_on_options(
    hass: HomeAssistant, entry: EnphaseConfigEntry
) -> None:
    """Reload on an options change so the poll interval and limit maximum apply."""
    if entry.options == entry.runtime_data.options:
        return
    await hass.config_entries.async_reload(entry.entry_id)


async def async_unload_entry(hass: HomeAssistant, entry: EnphaseConfigEntry) -> bool:
    """Unload a config entry."""
    return await hass.config_entries.async_unload_platforms(entry, PLATFORMS)


async def async_remove_entry(hass: HomeAssistant, entry: ConfigEntry) -> None:
    """Delete the entry's token file and repair issue."""
    ir.async_delete_issue(hass, DOMAIN, installer_token_issue_id(entry.entry_id))
    await async_remove_token_file(hass, entry.entry_id)
