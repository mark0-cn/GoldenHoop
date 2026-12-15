"""Operate an enrolled workspace while keeping control of retries and generations."""

import json
from pathlib import Path
import time
from uuid import uuid4

from ._desktop import DesktopLifecycleState, WorkspaceDesktop, resource_id
from ._protocol import ProtocolError, WaitTimeout
from .client import Client


class Desktop:
    """A desktop handle. Closing it only releases the local HTTP connection."""

    def __init__(self, client: Client, state: DesktopLifecycleState, *, owns_client: bool = False):
        self.client = client
        self.workspace_id = state["workspace_id"]
        self._owns_client = owns_client
        self._state = state

    @staticmethod
    def _client(client: Client | None) -> Client:
        return client or Client.from_env()

    @classmethod
    def create(cls, *, key: str | None = None, size: str = "1024x768", client: Client | None = None,
               idle_seconds: int | None = None, retention_seconds: int | None = None, pool_id: str | None = None):
        """Use pool_id to claim a default desktop with its original expiry. Retain the same key on retry."""
        connection = cls._client(client)
        try:
            state = connection.create_workspace_desktop(str(uuid4()) if key is None else key, size=size,
                                                        idle_seconds=idle_seconds, retention_seconds=retention_seconds,
                                                        pool_id=pool_id)
            return cls(connection, state, owns_client=client is None)
        except BaseException:
            if client is None:
                connection.close()
            raise

    @classmethod
    def connect(cls, workspace_id: str, *, client: Client | None = None, auto_resume: bool = False):
        """Read the current generation. Set auto_resume to wake a hibernated workspace."""
        wid = resource_id(workspace_id)
        connection = cls._client(client)
        try:
            desktop = cls(connection, connection.workspace_desktop_state(wid), owns_client=client is None)
            if auto_resume:
                desktop.resume()
            return desktop
        except BaseException:
            if client is None:
                connection.close()
            raise

    def _binding(self) -> WorkspaceDesktop:
        bound = self.client.workspace_desktop(self.workspace_id)
        if (bound["generation"], bound["sandbox_id"]) != (self._state["generation"], self._state["sandbox_id"]):
            raise ProtocolError("desktop changed, reconnect before sending input")
        return bound

    def _transition(self, action: str, pending: str, goal: str, timeout: float) -> DesktopLifecycleState:
        if not 0 < timeout <= 3600:
            raise ValueError("timeout must be between 0 and 3600 seconds")
        end = time.monotonic() + timeout
        generation = self._state["generation"]
        read = self.client.workspace_desktop_state
        state = read(self.workspace_id)
        waking = action == "resume" and (self._state["phase"] != "active" or state["phase"] != "active")
        if state["generation"] == generation and state["phase"] not in (pending, goal):
            expected = "active" if action == "hibernate" else "hibernated"
            if state["phase"] != expected:
                raise ProtocolError(f"cannot {action} a desktop in {state['phase']}")
            change = getattr(self.client, action + "_workspace")
            state = change(self.workspace_id, generation)
        while state["phase"] == pending and state["generation"] == generation:
            if time.monotonic() >= end:
                raise WaitTimeout(self.workspace_id)
            time.sleep(0.5)
            state = read(self.workspace_id)
        valid = state["generation"] == generation and state["sandbox_id"] == self._state["sandbox_id"]
        if waking:
            valid = state["generation"] == generation + 1 and state["sandbox_id"] != self._state["sandbox_id"]
        if state["phase"] != goal or not valid:
            raise ProtocolError(f"unexpected desktop generation or phase ({state['phase']})")
        self._state = state
        return state.copy()

    def hibernate(self, *, timeout: float = 420):
        """Wait for checkpoint completion. A timeout leaves the operation in progress."""
        return self._transition("hibernate", "hibernating", "hibernated", timeout)

    def resume(self, *, timeout: float = 420):
        """Wait for the replacement to become active before allowing input."""
        return self._transition("resume", "resuming", "active", timeout)

    def discard(self, *, timeout: float = 420):
        """Permanently collect the retained checkpoint of a hibernated workspace."""
        return self._transition("discard", "discarding", "discarded", timeout)

    def stream_url(self) -> str:
        """Request a short-lived, single-use browser URL. Treat it as a secret."""
        return self.client.desktop_viewer_link(self._binding()).url

    def open(self) -> str:
        """Return a one-use viewer URL. The caller chooses a trusted browser."""
        return self.stream_url()

    def browser(self) -> "Browser":
        """Control Chromium in this workspace without publishing a debugging port."""
        return Browser(self)

    def screenshot(self, path: str | Path | None = None, *, region=None, key=None) -> bytes:
        frame = self.client.desktop_screenshot(self._binding(), key or str(uuid4()), region=region)
        if path is not None:
            Path(path).write_bytes(frame)
        return frame

    def launch(self, app: str, *, key=None):
        self.client.desktop_launch(self._binding(), app, key or str(uuid4()))

    def type(self, text: str, *, key=None):
        self.client.desktop_write(self._binding(), text, key or str(uuid4()))

    def press(self, chord: str, *, key=None):
        self.client.desktop_key(self._binding(), "Return" if chord == "Enter" else chord, key or str(uuid4()))

    def move(self, x: int, y: int, *, key=None):
        self.client.desktop_pointer(self._binding(), "move", x, y, key=key or str(uuid4()))

    def click(self, x: int, y: int, button: int = 1, *, key=None):
        self.client.desktop_pointer(self._binding(), "click", x, y, button, key=key or str(uuid4()))

    def double_click(self, x: int, y: int, button: int = 1, *, key=None):
        self.client.desktop_pointer(self._binding(), "double", x, y, button, key=key or str(uuid4()))

    def drag(self, x: int, y: int, end_x: int, end_y: int, *, key=None):
        self.client.desktop_pointer(self._binding(), "drag", x, y, end_x, end_y, key=key or str(uuid4()))

    def scroll(self, steps: int, *, key=None):
        self.client.desktop_scroll(self._binding(), steps, key or str(uuid4()))

    def close(self):
        if self._owns_client:
            self.client.close()

    def __enter__(self):
        return self

    def __exit__(self, *exc):
        self.close()


class Browser:
    """Guest CDP operations on the current Chromium tab."""

    def __init__(self, desktop: Desktop):
        self._desktop = desktop

    def _call(self, action: str, **params):
        cmd = ["browser", json.dumps({"action": action, **params}, ensure_ascii=False)]
        data = self._desktop.client._desktop_action(self._desktop._binding(), cmd, str(uuid4()), 4194304)
        if action == "screenshot":
            if not data.startswith(b"\x89PNG\r\n\x1a\n") or not data.endswith(b"IEND\xaeB\x60\x82"):
                raise ProtocolError("incomplete browser screenshot")
            return data
        try:
            return json.loads(data)["result"]
        except (ValueError, KeyError, TypeError) as error:
            raise ProtocolError("invalid Chromium response") from error

    def goto(self, url: str) -> str:
        return self._call("goto", url=url)

    def click(self, selector: str) -> bool:
        return self._call("click", selector=selector)

    def fill(self, selector: str, value: str) -> bool:
        return self._call("fill", selector=selector, value=value)

    def text(self, selector: str) -> str:
        return self._call("text", selector=selector)

    def snapshot(self) -> dict:
        return self._call("snapshot")

    def screenshot(self, path: str | Path | None = None) -> bytes:
        data = self._call("screenshot")
        if path is not None:
            Path(path).write_bytes(data)
        return data
