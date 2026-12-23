#!/usr/bin/env python3
"""SAI-174 model-driver helper (used by the authorized model runs).

A thin stdio MCP client that logs every exchange's byte counts
and wall time to a JSONL evidence file, so a driver-agent run
is reproducible and host-verifiable without trusting the
agent's arithmetic. The driver agent chooses the call sequence
(its turns); this helper only measures transport.

Usage from a driver script:

    import sys; sys.path.insert(0, "scripts")
    from sai174_mcp_driver import McpSession, Recorder

    rec = Recorder("target/sai174-model/clock-direct.jsonl",
                   route="mcp-direct", brief="clock",
                   attempt_id="model:mcp-direct:clock:run-001")
    with McpSession("target/release/saiakera",
                    ["--root", ".", "--store", "target/sai174-store"],
                    rec, label="clock-direct") as s:
        s.call("saiakera_film_report", {})
        ...
    rec.outcome({...hard-criteria fields...}, turns=N, corrective_prompts=K)

`attempt_id` is the unique immutable join key for the run: the
report joins per-run token telemetry by this ID only, never by
(route, brief, position). Pass an explicit ID per run; when
omitted a random one is generated for this Recorder instance so
new captures are always joinable. Conformance controls must use
their own namespace (e.g. "conformance:...") and are excluded
from benchmark denominators structurally by the report.

Exchange lines record `rpc_ok` (no JSON-RPC error) separately
from `tool_is_error` (MCP tool result `isError`); the legacy
`ok` field is their conjunction (tool success), so an RPC
success carrying a tool error never reads as a success.

Tokens are never estimated here: no field claims them.
"""

import json
import subprocess
import time
import uuid


class Recorder:
    def __init__(self, path, route, brief, attempt_id=None):
        self.path = path
        self.route = route
        self.brief = brief
        self.attempt_id = attempt_id or f"attempt-{uuid.uuid4()}"
        self.seq = 0
        with open(path, "w", encoding="utf-8") as fh:
            fh.write(json.dumps({
                "type": "run_start", "route": route, "brief": brief,
                "attempt_id": self.attempt_id,
                "driver": "model-subagent(same-runtime-model)",
                "tokens": "NOT_RUN",
            }) + "\n")

    def exchange(self, label, tool, req_bytes, resp_bytes, ms, ok,
                 rpc_ok=None, tool_is_error=None):
        self.seq += 1
        if rpc_ok is None:
            rpc_ok = ok
        if tool_is_error is None:
            tool_is_error = False
        with open(self.path, "a", encoding="utf-8") as fh:
            fh.write(json.dumps({
                "type": "exchange", "seq": self.seq, "label": label,
                "tool": tool, "req_bytes": req_bytes, "resp_bytes": resp_bytes,
                "ms": round(ms, 3), "ok": ok,
                "rpc_ok": rpc_ok, "tool_is_error": tool_is_error,
                "attempt_id": self.attempt_id,
                "route": self.route, "brief": self.brief,
            }) + "\n")

    def note(self, label, fields):
        with open(self.path, "a", encoding="utf-8") as fh:
            fh.write(json.dumps({
                "type": "note", "label": label, "route": self.route,
                "brief": self.brief, "attempt_id": self.attempt_id,
                **fields,
            }) + "\n")

    def outcome(self, fields, turns, corrective_prompts=0, retries=0):
        with open(self.path, "a", encoding="utf-8") as fh:
            fh.write(json.dumps({
                "type": "outcome", "route": self.route, "brief": self.brief,
                "attempt_id": self.attempt_id,
                "turns_declared_by_driver": turns,
                "corrective_prompts_declared_by_driver": corrective_prompts,
                "retries_declared_by_driver": retries,
                "tokens": "NOT_RUN", **fields,
            }) + "\n")


class McpSession:
    def __init__(self, binary, mcp_args, recorder, label):
        self.binary = binary
        self.mcp_args = mcp_args
        self.rec = recorder
        self.label = label
        self.proc = None
        self.nid = 0
        self.startup_ms = None

    def __enter__(self):
        t0 = time.perf_counter()
        self.proc = subprocess.Popen(
            [self.binary, "mcp", *self.mcp_args],
            stdin=subprocess.PIPE, stdout=subprocess.PIPE,
            stderr=subprocess.PIPE)
        self.request("initialize", {
            "protocolVersion": "2024-11-05", "capabilities": {},
            "clientInfo": {"name": "sai174-model-driver", "version": "0"}})
        self.startup_ms = (time.perf_counter() - t0) * 1000.0
        self.rec.note("session_startup", {"startup_ms": round(self.startup_ms, 3)})
        self.notify("notifications/initialized", {})
        return self

    def __exit__(self, *exc):
        if self.proc is not None:
            try:
                self.proc.stdin.close()
                self.proc.wait(timeout=10)
            except Exception:
                self.proc.kill()
            err = self.proc.stderr.read() if self.proc.stderr else b""
            self.rec.note("session_end", {"stderr_bytes": len(err or b"")})
        return False

    def _send(self, msg):
        line = (json.dumps(msg) + "\n").encode("utf-8")
        self.proc.stdin.write(line)
        self.proc.stdin.flush()
        return len(line)

    def notify(self, method, params):
        self._send({"jsonrpc": "2.0", "method": method, "params": params})

    def request(self, method, params, label=None, tool=None):
        self.nid += 1
        t0 = time.perf_counter()
        req = self._send({"jsonrpc": "2.0", "id": self.nid,
                          "method": method, "params": params})
        line = self.proc.stdout.readline()
        ms = (time.perf_counter() - t0) * 1000.0
        resp = json.loads(line)
        rpc_ok = "error" not in resp
        result = resp.get("result") if isinstance(resp, dict) else None
        tool_is_error = (
            bool(result.get("isError")) if isinstance(result, dict) else False
        )
        ok = rpc_ok and not tool_is_error
        self.rec.exchange(label or method, tool or method, req, len(line), ms, ok,
                          rpc_ok=rpc_ok, tool_is_error=tool_is_error)
        return resp

    def call(self, tool, arguments, label=None):
        return self.request(
            "tools/call", {"name": tool, "arguments": arguments},
            label=label or tool, tool=tool)


def structured(resp):
    return resp["result"]["structuredContent"]


def find_revision(value):
    """First `revision` string anywhere in a JSON value (defensive)."""
    if isinstance(value, dict):
        if isinstance(value.get("revision"), str):
            return value["revision"]
        for item in value.values():
            found = find_revision(item)
            if found:
                return found
    elif isinstance(value, list):
        for item in value:
            found = find_revision(item)
            if found:
                return found
    return None
