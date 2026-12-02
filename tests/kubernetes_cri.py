"""Verify local image references through the same CRI used by kubelet."""
import json
import time


def inspect_pin(on_node, pin, *, timeout=15):
    # ctr returns before the CRI image store handles its ImageCreate event.
    # Wait only for the missing reference; command and identity errors must surface.
    deadline = time.monotonic() + timeout
    while True:
        images = json.loads(on_node("crictl", "images", "-o", "json"))["images"]
        if any(pin in (image.get("repoDigests") or []) for image in images):
            return json.loads(on_node("crictl", "inspecti", pin))["status"]
        if time.monotonic() >= deadline:
            raise TimeoutError(f"CRI did not index the local image reference {pin} within {timeout}s")
        time.sleep(0.25)
