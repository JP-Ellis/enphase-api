"""The grid profile select."""

from __future__ import annotations

from typing import TYPE_CHECKING

from homeassistant.components.select import SelectEntity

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
    """Add the grid profile select."""
    async_add_entities([GridProfileSelect(entry.runtime_data)])


class GridProfileSelect(EnphaseEntity, SelectEntity):
    """Chooses the grid profile the Envoy applies."""

    def __init__(self, coordinator: EnphaseCoordinator) -> None:
        """Create the select."""
        super().__init__(coordinator, "grid_profile")

    def _field(self, snapshot: Snapshot) -> object | None:
        return snapshot.grid_profile

    @property
    def options(self) -> list[str]:
        """
        The profiles the Envoy offers.

        A selected profile the Envoy does not list, such as a raw id, is
        included so that the current selection stays a valid option.
        """
        options = list(self.coordinator.data.grid_profiles or [])
        current = self.coordinator.data.grid_profile
        if current is not None and current not in options:
            options.append(current)
        return options

    @property
    def current_option(self) -> str | None:
        """The selected profile."""
        return self.coordinator.data.grid_profile

    async def async_select_option(self, option: str) -> None:
        """Select a grid profile."""
        await self._command(self.coordinator.controller.select_grid_profile(option))
