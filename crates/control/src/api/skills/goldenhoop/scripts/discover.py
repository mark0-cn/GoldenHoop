"""Read a GoldenHoop capability document with only Python's standard library."""
import json
import os
import ssl
from urllib.error import HTTPError
from urllib.parse import urlsplit
from urllib.request import HTTPRedirectHandler, HTTPSHandler, ProxyHandler, Request, build_opener


class SameService(HTTPRedirectHandler):
    def redirect_request(self, *args, **kwargs):
        return None


def service_root():
    endpoint = os.environ["GOLDENHOOP_ENDPOINT"]
    parsed = urlsplit(endpoint)
    if (not parsed.hostname or parsed.username is not None or parsed.password is not None
            or "\\" in endpoint or any(ord(c) < 33 for c in endpoint) or parsed.port == 0
            or parsed.query or parsed.fragment or parsed.scheme != "https" and
            not (parsed.scheme == "http" and parsed.hostname in ("127.0.0.1", "::1", "localhost"))):
        raise ValueError("configure an HTTPS service root without credentials or query parameters")
    return endpoint.rstrip("/")


def transport():
    context = ssl.create_default_context(cafile=os.environ.get("GOLDENHOOP_CA_FILE"))
    return build_opener(ProxyHandler({}), SameService, HTTPSHandler(context=context))



def read_manifest(root, etag=None):
    """Public, same-service request. Never attach the user's API credential."""
    if root != service_root():
        raise ValueError("unexpected service")
    request = Request(root + "/console/skills/goldenhoop/manifest.json",
                      headers={"If-None-Match": etag} if etag else {})
    try:
        with transport().open(request, timeout=10) as response:
            raw = response.read(128 * 1024 + 1)
            if len(raw) > 128 * 1024 or response.status != 200:
                raise ValueError("unexpected manifest")
            return json.loads(raw), response.headers.get("ETag")
    except HTTPError as exc:
        if exc.code == 304 and etag and exc.headers.get("ETag") == etag:
            exc.close()
            return None, etag
        raise


def read_service(*, manifest=False):
    endpoint = service_root()
    if manifest:
        return read_manifest(endpoint)[0]
    http = transport()
    token = os.environ["GOLDENHOOP_API_TOKEN"]
    if not token.isascii() or not token.isprintable() or " " in token or not 32 <= len(token) <= 512:
        raise ValueError("invalid credential format")
    request = Request(endpoint.rstrip("/") + "/v1/capabilities", headers={"Authorization": "Bearer " + token})
    with http.open(request, timeout=10) as response:
        data = json.loads(response.read(1024 * 1024))
    return data


def discover():
    data = read_service()
    if data.get("schema_version") != 1 or not isinstance(data.get("actions"), list):
        raise ValueError("unsupported contract")
    return data


if __name__ == "__main__":
    print(json.dumps(discover(), ensure_ascii=False))
