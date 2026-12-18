"""Config flow for the Enphase Envoy Controls integration."""

from __future__ import annotations

import logging
from collections.abc import Mapping
from typing import Any

import probatio as vol
from enphase_control import (
    Auth,
    AuthenticationError,
    Controller,
    EnphaseError,
)
from enphase_control import ConnectionError as EnphaseConnectionError
from homeassistant.config_entries import (
    ConfigEntry,
    ConfigFlow,
    ConfigFlowResult,
    OptionsFlow,
)
from homeassistant.const import CONF_HOST, CONF_PASSWORD, CONF_USERNAME
from homeassistant.core import callback

from . import async_remove_token_file, build_auth
from .const import (
    AUTH_ENLIGHTEN,
    AUTH_TOKEN,
    AUTH_TOKEN_FILE,
    CONF_AUTH_METHOD,
    CONF_EXPORT_LIMIT_MAX,
    CONF_POLL_INTERVAL,
    CONF_SERIAL,
    CONF_TOKEN,
    CONF_TOKEN_FILE,
    DEFAULT_EXPORT_LIMIT_MAX,
    DEFAULT_POLL_INTERVAL,
    DOMAIN,
    MIN_POLL_INTERVAL,
)

_LOGGER = logging.getLogger(__name__)

# The entry data field(s) each auth method collects.
_METHOD_FIELDS: dict[str, tuple[str, ...]] = {
    AUTH_ENLIGHTEN: (CONF_USERNAME, CONF_PASSWORD),
    AUTH_TOKEN: (CONF_TOKEN,),
    AUTH_TOKEN_FILE: (CONF_TOKEN_FILE,),
}


class EnphaseControlConfigFlow(ConfigFlow, domain=DOMAIN):
    """Configure one Envoy: host, then credentials, then validation."""

    VERSION = 1

    def __init__(self) -> None:
        """Start a flow with nothing collected."""
        self._host = ""
        self._serial = ""
        self._data: dict[str, str] = {}

    @staticmethod
    @callback
    def async_get_options_flow(config_entry: ConfigEntry) -> OptionsFlow:
        """Return the options flow of an entry."""
        return EnphaseControlOptionsFlow()

    # MARK: Steps

    async def async_step_user(
        self, user_input: dict[str, Any] | None = None
    ) -> ConfigFlowResult:
        """Ask for the host and read the serial from its unauthenticated `/info`."""
        errors: dict[str, str] = {}
        if user_input is not None:
            host = user_input[CONF_HOST]
            try:
                controller = await Controller.connect(host)
                info = await controller.device_info()
            except EnphaseConnectionError:
                errors["base"] = "cannot_connect"
            except Exception:
                _LOGGER.exception("Unexpected error reading the Envoy identity")
                errors["base"] = "unknown"
            else:
                self._host = host
                self._serial = info.serial
                await self.async_set_unique_id(info.serial)
                self._abort_if_unique_id_configured()
                return await self.async_step_auth_method()
        return self.async_show_form(
            step_id="user",
            data_schema=vol.Schema({vol.Required(CONF_HOST): str}),
            errors=errors,
        )

    async def async_step_auth_method(
        self, user_input: dict[str, Any] | None = None
    ) -> ConfigFlowResult:
        """Choose how to authenticate."""
        return self.async_show_menu(
            step_id="auth_method",
            menu_options=[AUTH_ENLIGHTEN, AUTH_TOKEN, AUTH_TOKEN_FILE],
        )

    async def async_step_enlighten(
        self, user_input: dict[str, Any] | None = None
    ) -> ConfigFlowResult:
        """Collect Enlighten credentials."""
        return await self._credentials_step(
            AUTH_ENLIGHTEN,
            {vol.Required(CONF_USERNAME): str, vol.Required(CONF_PASSWORD): str},
            user_input,
        )

    async def async_step_token(
        self, user_input: dict[str, Any] | None = None
    ) -> ConfigFlowResult:
        """Collect a pasted token."""
        return await self._credentials_step(
            AUTH_TOKEN, {vol.Required(CONF_TOKEN): str}, user_input
        )

    async def async_step_token_file(
        self, user_input: dict[str, Any] | None = None
    ) -> ConfigFlowResult:
        """Collect the path of a token file kept fresh elsewhere."""
        return await self._credentials_step(
            AUTH_TOKEN_FILE, {vol.Required(CONF_TOKEN_FILE): str}, user_input
        )

    async def async_step_owner_token(
        self, user_input: dict[str, Any] | None = None
    ) -> ConfigFlowResult:
        """Warn that only the PV limit works, and create the entry on confirm."""
        if user_input is not None:
            return self._create_entry()
        return self.async_show_form(step_id="owner_token")

    async def async_step_reauth(
        self, entry_data: Mapping[str, Any]
    ) -> ConfigFlowResult:
        """Ask again for the secrets of the entry's auth method."""
        method = entry_data[CONF_AUTH_METHOD]
        return await getattr(self, f"async_step_reauth_{method}")()

    async def async_step_reauth_enlighten(
        self, user_input: dict[str, Any] | None = None
    ) -> ConfigFlowResult:
        """Collect new Enlighten credentials."""
        return await self._reauth_step(
            AUTH_ENLIGHTEN,
            {vol.Required(CONF_USERNAME): str, vol.Required(CONF_PASSWORD): str},
            user_input,
        )

    async def async_step_reauth_token(
        self, user_input: dict[str, Any] | None = None
    ) -> ConfigFlowResult:
        """Collect a new pasted token."""
        return await self._reauth_step(
            AUTH_TOKEN, {vol.Required(CONF_TOKEN): str}, user_input
        )

    async def async_step_reauth_token_file(
        self, user_input: dict[str, Any] | None = None
    ) -> ConfigFlowResult:
        """Collect the token file path, to refresh the file or change the path."""
        return await self._reauth_step(
            AUTH_TOKEN_FILE, {vol.Required(CONF_TOKEN_FILE): str}, user_input
        )

    # MARK: Helpers

    async def _reauth_step(
        self,
        method: str,
        schema: dict[Any, Any],
        user_input: dict[str, Any] | None,
    ) -> ConfigFlowResult:
        entry = self._get_reauth_entry()
        errors: dict[str, str] = {}
        if user_input is not None:
            data = {
                **entry.data,
                **{key: user_input[key] for key in _METHOD_FIELDS[method]},
            }
            error, _ = await self._validate(data)
            if error is None:
                # The gateway behind the host must still be the entry's own.
                try:
                    info = await (
                        await Controller.connect(data[CONF_HOST])
                    ).device_info()
                except EnphaseError:
                    error = "cannot_connect"
                else:
                    await self.async_set_unique_id(info.serial)
                    self._abort_if_unique_id_mismatch()
                    await async_remove_token_file(self.hass, entry.entry_id)
                    return self.async_update_reload_and_abort(
                        entry, data_updates=user_input
                    )
            errors["base"] = error
        return self.async_show_form(
            step_id=f"reauth_{method}",
            data_schema=vol.Schema(schema),
            errors=errors,
        )

    async def _credentials_step(
        self,
        method: str,
        schema: dict[Any, Any],
        user_input: dict[str, Any] | None,
    ) -> ConfigFlowResult:
        errors: dict[str, str] = {}
        if user_input is not None:
            self._data = {
                CONF_HOST: self._host,
                CONF_SERIAL: self._serial,
                CONF_AUTH_METHOD: method,
                **{key: user_input[key] for key in _METHOD_FIELDS[method]},
            }
            error, limited = await self._validate(self._data)
            if error is None:
                if limited:
                    return await self.async_step_owner_token()
                return self._create_entry()
            errors["base"] = error
        return self.async_show_form(
            step_id=method, data_schema=vol.Schema(schema), errors=errors
        )

    async def _validate(self, data: dict[str, str]) -> tuple[str | None, bool]:
        """
        Check the credentials against the Envoy.

        Returns:
            The error key (or `None`) and whether the token lacks installer
            rights.
        """
        try:
            auth: Auth = build_auth(data)
            role: str | None = None
            if data[CONF_AUTH_METHOD] != AUTH_ENLIGHTEN:
                try:
                    role = await auth.role()
                except EnphaseError:
                    if data[CONF_AUTH_METHOD] == AUTH_TOKEN_FILE:
                        return "invalid_token_file", False
                    raise
            controller = await Controller.connect(data[CONF_HOST], auth)
            snapshot = await controller.snapshot()
        except AuthenticationError:
            return "invalid_auth", False
        except EnphaseConnectionError:
            return "cannot_connect", False
        except Exception:
            _LOGGER.exception("Unexpected error validating the Envoy credentials")
            return "unknown", False
        return None, role == "owner" or bool(snapshot.permission_denied)

    def _create_entry(self) -> ConfigFlowResult:
        return self.async_create_entry(title=f"Envoy {self._serial}", data=self._data)


class EnphaseControlOptionsFlow(OptionsFlow):
    """Tune the poll interval and the export-limit maximum."""

    async def async_step_init(
        self, user_input: dict[str, Any] | None = None
    ) -> ConfigFlowResult:
        """Collect the options."""
        if user_input is not None:
            return self.async_create_entry(data=user_input)
        options = self.config_entry.options
        schema = vol.Schema(
            {
                vol.Required(
                    CONF_POLL_INTERVAL,
                    default=options.get(CONF_POLL_INTERVAL, DEFAULT_POLL_INTERVAL),
                ): vol.All(int, vol.Range(min=MIN_POLL_INTERVAL)),
                vol.Required(
                    CONF_EXPORT_LIMIT_MAX,
                    default=options.get(
                        CONF_EXPORT_LIMIT_MAX, DEFAULT_EXPORT_LIMIT_MAX
                    ),
                ): vol.All(int, vol.Range(min=1)),
            }
        )
        return self.async_show_form(step_id="init", data_schema=schema)
