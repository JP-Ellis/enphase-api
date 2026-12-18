"""The export-limit and PV-limit numbers."""

from __future__ import annotations

import math
from typing import TYPE_CHECKING

from homeassistant.components.number import NumberEntity, NumberMode
from homeassistant.const import PERCENTAGE, UnitOfPower
from homeassistant.exceptions import ServiceValidationError

from .const import CONF_EXPORT_LIMIT_MAX, DEFAULT_EXPORT_LIMIT_MAX
from .entity import EnphaseEntity

if TYPE_CHECKING:
    from enphase_control import Snapshot
    from homeassistant.core import HomeAssistant
    from homeassistant.helpers.entity_platform import AddEntitiesCallback

    from . import EnphaseConfigEntry
    from .coordinator import EnphaseCoordinator


async def async_setup_entry(
    hass: HomeAssistant,
    entry: EnphaseConfigEntry,
    async_add_entities: AddEntitiesCallback,
) -> None:
    """Add the export-limit and PV-limit numbers."""
    coordinator = entry.runtime_data
    async_add_entities([ExportLimitNumber(coordinator), PvLimitNumber(coordinator)])


class ExportLimitNumber(EnphaseEntity, NumberEntity):
    """The grid export limit in watts."""

    _attr_native_min_value = 0
    _attr_native_step = 1
    _attr_native_unit_of_measurement = UnitOfPower.WATT
    _attr_mode = NumberMode.BOX

    def __init__(self, coordinator: EnphaseCoordinator) -> None:
        """Create the number."""
        super().__init__(coordinator, "export_limit")
        self._attr_native_max_value = coordinator.entry.options.get(
            CONF_EXPORT_LIMIT_MAX, DEFAULT_EXPORT_LIMIT_MAX
        )

    def _field(self, snapshot: Snapshot) -> object | None:
        # The value is `None` while the limit is disabled, so availability
        # follows whether the limit was read at all.
        return snapshot.export_limit_enabled

    @property
    def native_value(self) -> float | None:
        """The limit in watts, or `None` while the limit is disabled."""
        return self.coordinator.data.export_limit_w

    async def async_set_native_value(self, value: float) -> None:
        """Enable an export limit of `value` watts."""
        if not math.isfinite(value):
            msg = f"The export limit must be a finite number, not {value}"
            raise ServiceValidationError(msg)
        await self._command(self.coordinator.controller.set_export_limit(value))


class PvLimitNumber(EnphaseEntity, NumberEntity):
    """The PV production limit as a percentage."""

    _attr_native_min_value = 0
    _attr_native_max_value = 100
    _attr_native_step = 1
    _attr_native_unit_of_measurement = PERCENTAGE
    _attr_mode = NumberMode.BOX

    def __init__(self, coordinator: EnphaseCoordinator) -> None:
        """Create the number."""
        super().__init__(coordinator, "pv_limit")

    def _field(self, snapshot: Snapshot) -> object | None:
        return snapshot.pv_limit_percent

    @property
    def native_value(self) -> float | None:
        """The limit in percent."""
        return self.coordinator.data.pv_limit_percent

    async def async_set_native_value(self, value: float) -> None:
        """Enable a PV production limit of `value` percent."""
        await self._command(self.coordinator.controller.set_pv_limit(int(value)))
