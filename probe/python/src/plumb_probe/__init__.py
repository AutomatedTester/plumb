"""What an application imports to talk to the service probe Plumb loaded
into its process (``import plumb_probe``). Each call does nothing when the
service runs without Plumb. The probe itself is in ``_service``; it starts
from ``sitecustomize`` before the application runs.
"""

from . import _service

__all__ = ["declare", "connected"]


def declare(id, detail=None):
    """Declares work the probe cannot see for itself, such as a message the
    service waits on. The function it returns ends the work. Work declared
    with the name of one of the service's ``periodic`` entries in plumb.toml
    is periodic: settling never waits for it."""
    probe = _service.current
    if probe is None or not probe.connected:
        return lambda: None
    return probe.work.declare(id, detail)


def connected():
    """Whether the service runs under Plumb with its probe connected."""
    probe = _service.current
    return probe is not None and probe.connected
