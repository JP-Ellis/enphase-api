"""Polling of the Envoy's controls."""

from __future__ import annotations

import logging
from collections.abc import Mapping
from datetime import timedelta
from typing import TYPE_CHECKING

from enphase_control import (
    AuthenticationError,
    Controller,
    DeviceInfo,
    EnphaseError,
    Snapshot,
)
from enphase_control import ConnectionError as EnphaseConnectionError
from homeassistant.exceptions import ConfigEntryAuthFailed
from homeassistant.helpers import issue_registry as ir
from homeassistant.helpers.update_coordinator import DataUpdateCoordinator, UpdateFailed

from .const import CONF_POLL_INTERVAL, DEFAULT_POLL_INTERVAL, DOMAIN

if TYPE_CHECKING:
    from homeassistant.config_entries import ConfigEntry
    from homeassistant.core import HomeAssistant

_LOGGER = logging.getLogger(__name__)


def installer_token_issue_id(entry_id: str) -> str:
    """The id of the repair issue asking for an installer token."""
    return f"installer_token_{entry_id}"


class EnphaseCoordinator(DataUpdateCoordinator[Snapshot]):
    """Reads every control of one Envoy on a fixed interval."""

    config_entry: ConfigEntry

    def __init__(
        self,
        hass: HomeAssistant,
        entry: ConfigEntry,
        controller: Controller,
        device: DeviceInfo,
    ) -> None:
        """
        Create the coordinator.

        Args:
            hass:
                The Home Assistant instance.

            entry:
                The config entry; its options set the poll interval.

            controller:
                The controller of the Envoy.

            device:
                The Envoy's identity.
        """
        super().__init__(
            hass,
            _LOGGER,
            config_entry=entry,
            name=DOMAIN,
            update_interval=timedelta(
                seconds=entry.options.get(CONF_POLL_INTERVAL, DEFAULT_POLL_INTERVAL)
            ),
        )
        self.controller = controller
        self.device = device
        self.entry = entry
        self.options = dict(entry.options)
        self._field_errors: dict[str, str] = {}

    def _log_field_errors(self, errors: Mapping[str, str]) -> None:
        """
        Log the fields that failed, and those that recovered, since the last poll.

        A change in the failing fields or their messages logs a warning, and
        an unchanged failure logs at debug.

        Args:
            errors:
                The message of every failed field, by field name.
        """
        for name in sorted(self._field_errors.keys() - errors.keys()):
            _LOGGER.info("Reading %s recovered", name)
        if errors:
            level = logging.DEBUG if errors == self._field_errors else logging.WARNING
            _LOGGER.log(
                level,
                "Could not read %s",
                "; ".join(
                    f"{name}: {message}" for name, message in sorted(errors.items())
                ),
            )
        self._field_errors = dict(errors)

    async def _async_update_data(self) -> Snapshot:
        try:
            snapshot = await self.controller.snapshot()
        except AuthenticationError as error:
            raise ConfigEntryAuthFailed(str(error)) from error
        except EnphaseConnectionError as error:
            msg = f"The Envoy is unreachable: {error}"
            raise UpdateFailed(msg) from error
        except EnphaseError as error:
            raise UpdateFailed(str(error)) from error

        self._log_field_errors(snapshot.errors)
        issue_id = installer_token_issue_id(self.entry.entry_id)
        if snapshot.permission_denied:
            ir.async_create_issue(
                self.hass,
                DOMAIN,
                issue_id,
                is_fixable=False,
                severity=ir.IssueSeverity.WARNING,
                translation_key="installer_token_required",
            )
        else:
            ir.async_delete_issue(self.hass, DOMAIN, issue_id)
        return snapshot
