"""Asking a model to look at evidence: images and a question, answered as
JSON to a schema.

Two ways to reach a model:
- cli: the `claude` command (the Claude Code subscription), one process
  a question, tools off and a short system prompt of the task's own;
- api: the Messages API, when ANTHROPIC_API_KEY is set.

Answers are cached by everything that goes into them (model, prompt,
images, schema), so asking again costs nothing. Tiers name the model a
stage uses: triage looks at everything cheaply, review checks what
triage proposes, deep takes what neither settles."""

from __future__ import annotations

import base64
import hashlib
import json
import os
import subprocess
import time
from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass, field

from .config import cache_dir

TIERS = {"triage": "haiku", "review": "sonnet", "deep": "opus"}
API_MODELS = {"haiku": "claude-haiku-5-5", "sonnet": "claude-sonnet-5-5", "opus": "claude-opus-5-5"}
# Per million tokens, input and output, for the API's spend accounting.
API_PRICES = {"haiku": (1.0, 5.0), "sonnet": (3.0, 15.0), "opus": (5.0, 25.0)}


@dataclass
class Ask:
    task: str
    system: str
    text: str
    schema: dict
    images: list[bytes] = field(default_factory=list)
    model: str = TIERS["triage"]

    def key(self) -> str:
        h = hashlib.sha256()
        for part in (self.model, self.system, self.text, json.dumps(self.schema, sort_keys=True)):
            h.update(part.encode())
            h.update(b"\0")
        for im in self.images:
            h.update(hashlib.sha256(im).digest())
        return h.hexdigest()


@dataclass
class Answer:
    output: dict | None
    cost: float
    cached: bool
    model: str
    input_tokens: int = 0
    output_tokens: int = 0
    error: str = ""


def _media(im: bytes) -> str:
    return "image/png" if im[:4] == b"\x89PNG" else "image/jpeg"


def _content(a: Ask) -> list[dict]:
    blocks: list[dict] = [{"type": "image", "source": {"type": "base64", "media_type": _media(im), "data": base64.b64encode(im).decode()}} for im in a.images]
    blocks.append({"type": "text", "text": a.text})
    return blocks


def _cli(a: Ask) -> Answer:
    msg = {"type": "user", "message": {"role": "user", "content": _content(a)}}
    cmd = [
        "claude", "-p", "--model", a.model, "--input-format", "stream-json", "--output-format", "stream-json", "--verbose",
        "--tools", "", "--strict-mcp-config", "--setting-sources", "", "--disable-slash-commands", "--no-session-persistence",
        "--system-prompt", a.system, "--json-schema", json.dumps(a.schema),
    ]
    p = subprocess.run(cmd, input=json.dumps(msg) + "\n", capture_output=True, text=True, timeout=600)
    result = None
    for line in p.stdout.splitlines():
        try:
            j = json.loads(line)
        except json.JSONDecodeError:
            continue
        if j.get("type") == "result":
            result = j
    if not result:
        return Answer(None, 0.0, False, a.model, error=(p.stderr or p.stdout)[-500:])
    usage = result.get("usage", {})
    tin = usage.get("input_tokens", 0) + usage.get("cache_creation_input_tokens", 0) + usage.get("cache_read_input_tokens", 0)
    out = result.get("structured_output")
    err = "" if out is not None else f"no structured output: {str(result.get('result'))[:300]}"
    return Answer(out, result.get("total_cost_usd", 0.0), False, a.model, tin, usage.get("output_tokens", 0), err)


def _api(a: Ask) -> Answer:
    import httpx

    tool = {"name": "answer", "description": "Give the answer.", "input_schema": a.schema}
    body = {
        "model": API_MODELS.get(a.model, a.model),
        "max_tokens": 4096,
        "system": a.system,
        "messages": [{"role": "user", "content": _content(a)}],
        "tools": [tool],
        "tool_choice": {"type": "tool", "name": "answer"},
    }
    headers = {"x-api-key": os.environ["ANTHROPIC_API_KEY"], "anthropic-version": "2023-06-01", "content-type": "application/json"}
    for attempt in range(5):
        r = httpx.post("https://api.anthropic.com/v1/messages", json=body, headers=headers, timeout=600)
        if r.status_code in (429, 500, 529) and attempt < 4:
            time.sleep(2 ** attempt * 3)
            continue
        r.raise_for_status()
        j = r.json()
        out = next((c["input"] for c in j["content"] if c["type"] == "tool_use"), None)
        u = j.get("usage", {})
        pin, pout = API_PRICES.get(a.model, (0, 0))
        cost = (u.get("input_tokens", 0) * pin + u.get("output_tokens", 0) * pout) / 1e6
        return Answer(out, cost, False, a.model, u.get("input_tokens", 0), u.get("output_tokens", 0), "" if out else "no answer")
    return Answer(None, 0.0, False, a.model, error="api gave up")


def backend() -> str:
    return os.environ.get("CIP_BACKEND") or ("api" if os.environ.get("ANTHROPIC_API_KEY") else "cli")


def ask(a: Ask, catalog=None) -> Answer:
    path = cache_dir("llm") / f"{a.key()}.json"
    if path.exists():
        j = json.loads(path.read_text())
        return Answer(j["output"], 0.0, True, a.model, j.get("input_tokens", 0), j.get("output_tokens", 0))
    ans = None
    for _ in range(2):
        ans = (_api if backend() == "api" else _cli)(a)
        if ans.output is not None:
            break
    if ans.output is not None:
        path.write_text(json.dumps({"output": ans.output, "cost": ans.cost, "model": a.model, "task": a.task, "input_tokens": ans.input_tokens, "output_tokens": ans.output_tokens}))
    if catalog is not None:
        catalog.add_spend(a.model, a.task, ans.cost, ans.input_tokens, ans.output_tokens, False)
    return ans


def ask_many(asks: list[Ask], catalog=None, workers: int = 6) -> list[Answer]:
    with ThreadPoolExecutor(workers) as pool:
        answers = list(pool.map(lambda a: ask(a), asks))
    if catalog is not None:
        for a, ans in zip(asks, answers):
            catalog.add_spend(a.model, a.task, ans.cost, ans.input_tokens, ans.output_tokens, ans.cached)
        catalog.commit()
    return answers
