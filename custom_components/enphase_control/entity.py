"""The base entity of the Envoy controls."""

from __future__ import annotations

from collections.abc import Awaitable
from typing import TYPE_CHECKING

from enphase_control import EnphaseError, InvalidInputError
from homeassistant.exceptions import HomeAssistantError, ServiceValidationError
from homeassistant.helpers.device_registry import DeviceInfo
from homeassistant.helpers.update_coordinator import CoordinatorEntity

from .coordinator import EnphaseCoordinator

if TYPE_CHECKING:
    from enphase_control import Snapshot


class EnphaseEntity(CoordinatorEntity[EnphaseCoordinator]):
    """A control of the Envoy, attached to the Envoy's device."""

    _attr_has_entity_name = True

    def __init__(self, coordinator: EnphaseCoordinator, key: str) -> None:
        """
        Create the entity.

        Args:
            coordinator:
                The coordinator polling the Envoy.

            key:
                The entity's key, which is also its translation key.
        """
        super().__init__(coordinator)
        device = coordinator.device
        self._attr_translation_key = key
        self._attr_unique_id = f"{device.serial}_{key}"
        self._attr_device_info = DeviceInfo(
            identifiers={("enphase_envoy", device.serial)},
            manufacturer="Enphase",
            model=device.model,
            sw_version=device.firmware,
            serial_number=device.serial,
        )

    def _field(self, snapshot: Snapshot) -> object | None:
        """The snapshot field that makes the entity available when it is read."""
        raise NotImplementedError

    @property
    def available(self) -> bool:
        """Whether the Envoy is reachable and this control was read."""
        return super().available and self._field(self.coordinator.data) is not None

    async def _command(self, call: Awaitable[None]) -> None:
        """
        Await a controller setter, then refresh to show the read-back state.

        The refresh also follows a failed setter, which may have applied part
        of the change, such as switching only some inverters.

        Args:
            call:
                The pending setter.

        Raises:
            ServiceValidationError:
                The Envoy's client rejected the value.

            HomeAssistantError:
                The setter failed for any other reason.
        """
        try:
            await call
        except InvalidInputError as error:
            raise ServiceValidationError(str(error)) from error
        except EnphaseError as error:
            raise HomeAssistantError(str(error)) from error
        finally:
            await self.coordinator.async_request_refresh()
