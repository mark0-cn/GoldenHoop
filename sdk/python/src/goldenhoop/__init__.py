"""GoldenHoop clients. Use a lease context for confirmed ephemeral cleanup."""
from ._protocol import (
    ApiError, CleanupError, Command, CreateSandbox, CreateArtifact, ArtifactError, Error, ObservationError,
    ProtocolError, RunOutput, TransportError, UncertainRequest, WaitTimeout,
    SessionSpec, SessionControl, SessionControlError,
    CodeContextSpec, CodeRunSpec, CodeRunOutput, CodeObservationError,
    CreateIsolatedSession, CreateSnapshot, RestoreSnapshot,
    CreateTemplate, TemplateSpec, PublishTemplateVersion, AllocateTemplateVersion,
)
from ._workbench import SandboxBinding, VmStatus
from .client import Client, SandboxLease
from .development import Development, detect_environment, source_manifest
from .desktop import Desktop
from .agent import GoldenHoop, Sandbox
from .managed import ManagedSandbox
from .async_client import AsyncClient, AsyncSandboxLease
from ._batches import CreateSandboxBatch
from ._pools import CreateSandboxPool
from ._desktop import DesktopLifecycleState, DesktopViewerLink, WorkspaceDesktop, desktop_socket_path

__all__ = [
    "GoldenHoop", "Sandbox", "ManagedSandbox", "Development", "detect_environment", "source_manifest",
    "Client", "AsyncClient", "SandboxBinding", "VmStatus", "SandboxLease", "AsyncSandboxLease", "Command",
    "CreateSandbox", "CreateArtifact", "ArtifactError", "RunOutput", "Error", "ApiError", "ProtocolError",
    "CreateSandboxBatch", "CreateSandboxPool",
    "Desktop", "DesktopLifecycleState", "DesktopViewerLink", "WorkspaceDesktop", "desktop_socket_path",
    "TransportError", "ObservationError", "UncertainRequest", "WaitTimeout", "CleanupError",
    "SessionSpec", "SessionControl", "SessionControlError",
    "CodeContextSpec", "CodeRunSpec", "CodeRunOutput", "CodeObservationError",
    "CreateIsolatedSession", "CreateSnapshot", "RestoreSnapshot",
    "CreateTemplate", "TemplateSpec", "PublishTemplateVersion", "AllocateTemplateVersion",
]
