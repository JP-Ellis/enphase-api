from collections.abc import Awaitable
from typing import final

__all__ = [
    "Auth",
    "AuthenticationError",
    "ConnectionError",
    "Controller",
    "DeviceInfo",
    "DeviceRejectedError",
    "EnphaseError",
    "InvalidInputError",
    "PermissionError",
    "Snapshot",
    "__version__",
]

__version__: str

@final
class Auth:
    """How a `Controller` authenticates to the gateway."""

    @staticmethod
    def enlighten(username: str, password: str, serial: str) -> Auth:
        """Fetch tokens from the Enphase cloud for the gateway `serial`."""

    @staticmethod
    def token(jwt: str) -> Auth:
        """Use one fixed token. Raises `AuthenticationError` if `jwt` is not a token."""

    @staticmethod
    def token_file(path: str) -> Auth:
        """Read the token from `path` each time one is needed."""

    def role(self) -> Awaitable[str | None]:
        """Resolve the token's `enphaseUser` claim, or `None` for Enlighten."""

@final
class Controller:
    """The controls of one gateway."""

    @staticmethod
    def connect(
        host: str,
        auth: Auth | None = None,
        token_path: str | None = None,
    ) -> Awaitable[Controller]:
        """
        Prepare a controller for the gateway at `host`.

        A `host` containing `://` is a base URL; anything else is a host name
        reached over HTTPS. No request is sent until a method is called.
        """

    def device_info(self) -> Awaitable[DeviceInfo]:
        """Read the gateway's identity."""

    def snapshot(self) -> Awaitable[Snapshot]:
        """Read every control, keeping each field's failure."""

    def set_panels(self, on: bool) -> Awaitable[None]:
        """Turn the whole panel array on or off."""

    def set_export_limit(self, watts: float) -> Awaitable[None]:
        """Enable an export limit of `watts`."""

    def set_pv_limit(self, percent: int) -> Awaitable[None]:
        """Enable a PV production limit of `percent` (0 to 100)."""

    def select_grid_profile(self, profile: str) -> Awaitable[None]:
        """Select the grid profile with `profile_id` `profile`."""

@final
class Snapshot:
    """Every control read from the gateway."""

    @property
    def panels_on(self) -> bool | None: ...
    @property
    def export_limit_w(self) -> float | None:
        """The export limit in watts; `None` when disabled or unread."""
    @property
    def export_limit_enabled(self) -> bool | None: ...
    @property
    def pv_limit_percent(self) -> int | None: ...
    @property
    def grid_profile(self) -> str | None: ...
    @property
    def grid_profiles(self) -> list[str] | None: ...
    @property
    def permission_denied(self) -> list[str]:
        """Field names refused for this token's role."""
    @property
    def errors(self) -> dict[str, str]:
        """The message of every failed field, by field name."""

@final
class DeviceInfo:
    """The gateway's identity."""

    @property
    def serial(self) -> str: ...
    @property
    def firmware(self) -> str: ...
    @property
    def model(self) -> str: ...

class EnphaseError(Exception):
    """Base class of every error raised by `enphase_control`."""

class AuthenticationError(EnphaseError):
    """The credentials were refused or have expired."""

class PermissionError(EnphaseError):
    """The credentials are valid but their role may not do this."""

class ConnectionError(EnphaseError):
    """The gateway could not be reached."""

class InvalidInputError(EnphaseError):
    """An argument was out of range or malformed."""

class DeviceRejectedError(EnphaseError):
    """The gateway answered but refused the request."""
