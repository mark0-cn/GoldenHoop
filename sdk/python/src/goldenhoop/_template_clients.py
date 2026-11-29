"""Catalog management through the existing bounded request transport."""
from . import _templates as t
from ._protocol import CreateTemplate, PublishTemplateVersion, AllocateTemplateVersion, Json


class TemplateClientMixin:
    def allocate_template_version(self, template_id: str, request: AllocateTemplateVersion | Json, key: str) -> Json:
        tid, request = t.uid(template_id), t.allocation_request(request)
        return t.allocation(self._request("POST", f"v1/templates/{tid}/allocations", request, key=key), tid, request["version_id"])

    def template_allocation(self, sandbox_id: str) -> Json:
        target = t.uid(sandbox_id)
        return t.allocation(self._request("GET", f"v1/sandboxes/{target}/template-allocation"), target_id=target)

    def create_template(self, request: CreateTemplate | Json, key: str) -> Json:
        request = t.create_request(request)
        return t.created(self._request("POST", "v1/templates", request, key=key), request)

    def template(self, template_id: str) -> Json:
        tid = t.uid(template_id)
        return t.catalog(self._request("GET", f"v1/templates/{tid}"), tid)

    def list_templates(self, after: str | None = None, limit: int = 100) -> Json:
        after, params = t.parameters(after, limit)
        return t.page(self._request("GET", "v1/templates", params=params), after, limit)

    def publish_template_version(self, template_id: str, request: PublishTemplateVersion | Json, key: str) -> Json:
        tid, request = t.uid(template_id), t.publish_request(request)
        return t.published(self._request("POST", f"v1/templates/{tid}/versions", request, key=key), tid, request)

    def template_version(self, template_id: str, version_id: str) -> Json:
        tid, vid = t.uid(template_id), t.uid(version_id)
        return t.version(self._request("GET", f"v1/templates/{tid}/versions/{vid}"), tid, vid)

    def list_template_versions(self, template_id: str, after: str | None = None, limit: int = 100) -> Json:
        tid = t.uid(template_id)
        after, params = t.parameters(after, limit)
        return t.page(self._request("GET", f"v1/templates/{tid}/versions", params=params), after, limit, tid)

    def retire_template(self, template_id: str, key: str) -> Json:
        tid = t.uid(template_id)
        return t.operation(self._request("DELETE", f"v1/templates/{tid}", key=key), tid)

    def retire_template_version(self, template_id: str, version_id: str, key: str) -> Json:
        tid, vid = t.uid(template_id), t.uid(version_id)
        return t.operation(self._request("DELETE", f"v1/templates/{tid}/versions/{vid}", key=key), vid)


class AsyncTemplateClientMixin:
    async def allocate_template_version(self, template_id: str, request: AllocateTemplateVersion | Json, key: str) -> Json:
        tid, request = t.uid(template_id), t.allocation_request(request)
        return t.allocation(await self._request("POST", f"v1/templates/{tid}/allocations", request, key=key), tid, request["version_id"])

    async def template_allocation(self, sandbox_id: str) -> Json:
        target = t.uid(sandbox_id)
        return t.allocation(await self._request("GET", f"v1/sandboxes/{target}/template-allocation"), target_id=target)

    async def create_template(self, request: CreateTemplate | Json, key: str) -> Json:
        request = t.create_request(request)
        return t.created(await self._request("POST", "v1/templates", request, key=key), request)

    async def template(self, template_id: str) -> Json:
        tid = t.uid(template_id)
        return t.catalog(await self._request("GET", f"v1/templates/{tid}"), tid)

    async def list_templates(self, after: str | None = None, limit: int = 100) -> Json:
        after, params = t.parameters(after, limit)
        return t.page(await self._request("GET", "v1/templates", params=params), after, limit)

    async def publish_template_version(self, template_id: str, request: PublishTemplateVersion | Json, key: str) -> Json:
        tid, request = t.uid(template_id), t.publish_request(request)
        return t.published(await self._request("POST", f"v1/templates/{tid}/versions", request, key=key), tid, request)

    async def template_version(self, template_id: str, version_id: str) -> Json:
        tid, vid = t.uid(template_id), t.uid(version_id)
        return t.version(await self._request("GET", f"v1/templates/{tid}/versions/{vid}"), tid, vid)

    async def list_template_versions(self, template_id: str, after: str | None = None, limit: int = 100) -> Json:
        tid = t.uid(template_id)
        after, params = t.parameters(after, limit)
        return t.page(await self._request("GET", f"v1/templates/{tid}/versions", params=params), after, limit, tid)

    async def retire_template(self, template_id: str, key: str) -> Json:
        tid = t.uid(template_id)
        return t.operation(await self._request("DELETE", f"v1/templates/{tid}", key=key), tid)

    async def retire_template_version(self, template_id: str, version_id: str, key: str) -> Json:
        tid, vid = t.uid(template_id), t.uid(version_id)
        return t.operation(await self._request("DELETE", f"v1/templates/{tid}/versions/{vid}", key=key), vid)
