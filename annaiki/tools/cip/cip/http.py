"""HTTP fetches, cached on disk so a rerun costs no bandwidth."""

import hashlib
import json
import threading
import time
from pathlib import Path

import requests

from .config import USER_AGENT, cache_dir

_session = requests.Session()
_session.headers["User-Agent"] = USER_AGENT
_lock = threading.Lock()
_last: dict[str, float] = {}
# Seconds between requests to one host.
SPACING = {"overpass-api.de": 1.0, "api.openstreetmap.org": 0.5}
stats = {"requests": 0, "bytes": 0, "cached": 0}


def _key(url: str, params: dict | None) -> str:
    p = {k: v for k, v in (params or {}).items() if k != "access_token"}
    return hashlib.sha256(json.dumps([url, sorted(p.items())]).encode()).hexdigest()


def _path(kind: str, key: str) -> Path:
    d = cache_dir(kind) / key[:2]
    d.mkdir(exist_ok=True)
    return d / key


def _wait(url: str) -> None:
    host = url.split("/")[2]
    gap = SPACING.get(host)
    if not gap:
        return
    with _lock:
        now = time.monotonic()
        wait = _last.get(host, 0) + gap - now
        _last[host] = max(now, _last.get(host, 0) + gap)
    if wait > 0:
        time.sleep(wait)


def get(url: str, params: dict | None = None, headers: dict | None = None, kind: str = "http", max_age: float | None = None, retries: int = 4) -> bytes:
    """The body at `url`, from the cache when there (and younger than
    `max_age` seconds, if given)."""
    path = _path(kind, _key(url, params))
    if path.exists() and (max_age is None or time.time() - path.stat().st_mtime < max_age):
        stats["cached"] += 1
        return path.read_bytes()
    for attempt in range(retries):
        _wait(url)
        try:
            r = _session.get(url, params=params, headers=headers, timeout=120)
        except requests.RequestException:
            if attempt == retries - 1:
                raise
            time.sleep(2 ** attempt)
            continue
        if r.status_code in (429, 500, 502, 503, 504) and attempt < retries - 1:
            time.sleep(2 ** attempt * 2)
            continue
        r.raise_for_status()
        stats["requests"] += 1
        stats["bytes"] += len(r.content)
        tmp = path.with_suffix(".tmp")
        tmp.write_bytes(r.content)
        tmp.replace(path)
        return r.content
    raise RuntimeError(f"no response from {url}")


def get_json(url: str, params: dict | None = None, **kw) -> dict:
    return json.loads(get(url, params, **kw))


def post(url: str, data: dict, timeout: float = 600) -> bytes:
    _wait(url)
    r = _session.post(url, data=data, timeout=timeout)
    r.raise_for_status()
    stats["requests"] += 1
    stats["bytes"] += len(r.content)
    return r.content
