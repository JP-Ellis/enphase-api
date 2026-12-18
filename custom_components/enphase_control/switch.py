"""The panel switch."""

from __future__ import annotations

from typing import TYPE_CHECKING, Any

from homeassistant.components.switch import SwitchEntity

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
    """Add the panel switch."""
    async_add_entities([PanelsSwitch(entry.runtime_data)])


class PanelsSwitch(EnphaseEntity, SwitchEntity):
    """Turns the whole panel array on or off."""

    def __init__(self, coordinator: EnphaseCoordinator) -> None:
        """Create the switch."""
        super().__init__(coordinator, "panels")

    def _field(self, snapshot: Snapshot) -> object | None:
        return snapshot.panels_on

    @property
    def is_on(self) -> bool | None:
        """Whether the panels are producing."""
        return self.coordinator.data.panels_on

    async def async_turn_on(self, **kwargs: Any) -> None:  # noqa: ANN401
        """Turn the panels on."""
        await self._command(self.coordinator.controller.set_panels(True))

    async def async_turn_off(self, **kwargs: Any) -> None:  # noqa: ANN401
        """Turn the panels off."""
        await self._command(self.coordinator.controller.set_panels(False))
