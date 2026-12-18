"""Smoke test that the native extension is importable."""

import enphase_control


def test_version_matches_crate() -> None:
    assert enphase_control.__version__ == "0.1.0"
