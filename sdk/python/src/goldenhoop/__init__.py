"""GoldenHoop clients. Use a lease context for confirmed ephemeral cleanup."""
from ._protocol import (
    ApiError, CleanupError, Command, CreateSandbox, CreateArtifact, ArtifactError, Error, ObservationError,
    ProtocolError, RunOutput, TransportError, UncertainRequest, WaitTimeout,
    SessionSpec, SessionControl, SessionControlError,
    CodeContextSpec, CodeRunSpec, CodeRunOutput, CodeObservationError,
    CreateIsolatedSession, CreateSnapshot, RestoreSnapshot,
    CreateTemplate, TemplateSpec, PublishTemplateVersion, AllocateTemplateVersion,
)
from .client import Client, SandboxLease
from .async_client import AsyncClient, AsyncSandboxLease
from ._batches import CreateSandboxBatch
from ._pools import CreateSandboxPool

__all__ = [
    "Client", "AsyncClient", "SandboxLease", "AsyncSandboxLease", "Command",
    "CreateSandbox", "CreateArtifact", "ArtifactError", "RunOutput", "Error", "ApiError", "ProtocolError",
    "CreateSandboxBatch", "CreateSandboxPool",
    "TransportError", "ObservationError", "UncertainRequest", "WaitTimeout", "CleanupError",
    "SessionSpec", "SessionControl", "SessionControlError",
    "CodeContextSpec", "CodeRunSpec", "CodeRunOutput", "CodeObservationError",
    "CreateIsolatedSession", "CreateSnapshot", "RestoreSnapshot",
    "CreateTemplate", "TemplateSpec", "PublishTemplateVersion", "AllocateTemplateVersion",
]
