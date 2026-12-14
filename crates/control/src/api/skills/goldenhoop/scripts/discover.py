"""Read a GoldenHoop capability document with only Python's standard library."""
import json
import os
import ssl
from urllib.parse import urlsplit
from urllib.request import HTTPRedirectHandler, HTTPSHandler, ProxyHandler, Request, build_opener


class SameService(HTTPRedirectHandler):
    def redirect_request(self, *args, **kwargs):
        return None


def read_service(*, manifest=False):
    endpoint = os.environ["GOLDENHOOP_ENDPOINT"]
    parsed = urlsplit(endpoint)
    if (not parsed.hostname or parsed.username is not None or parsed.password is not None
            or parsed.query or parsed.fragment or parsed.scheme != "https" and
            not (parsed.scheme == "http" and parsed.hostname in ("127.0.0.1", "::1", "localhost"))):
        raise ValueError("configure an HTTPS service root without credentials or query parameters")
    context = ssl.create_default_context(cafile=os.environ.get("GOLDENHOOP_CA_FILE"))
    http = build_opener(ProxyHandler({}), SameService, HTTPSHandler(context=context))
    if manifest:
        with http.open(endpoint.rstrip("/") + "/console/skills/goldenhoop/manifest.json", timeout=10) as response:
            return json.loads(response.read(128 * 1024))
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
