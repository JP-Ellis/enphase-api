"""Constants for the Enphase Envoy Controls integration."""

from __future__ import annotations

DOMAIN = "enphase_control"

CONF_AUTH_METHOD = "auth_method"
CONF_SERIAL = "serial"
CONF_TOKEN = "token"  # noqa: S105
CONF_TOKEN_FILE = "token_file"  # noqa: S105

AUTH_ENLIGHTEN = "enlighten"
AUTH_TOKEN = "token"  # noqa: S105
AUTH_TOKEN_FILE = "token_file"  # noqa: S105

CONF_POLL_INTERVAL = "poll_interval"
CONF_EXPORT_LIMIT_MAX = "export_limit_max"

DEFAULT_POLL_INTERVAL = 30
MIN_POLL_INTERVAL = 10
DEFAULT_EXPORT_LIMIT_MAX = 5000
