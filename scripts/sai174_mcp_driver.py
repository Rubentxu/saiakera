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
                   route="mcp-direct", brief="clock")
    with McpSession("target/release/saiakera",
                    ["--root", ".", "--store", "target/sai174-store"],
                    rec, label="clock-direct") as s:
        s.call("saiakera_film_report", {})
        ...
    rec.outcome({...hard-criteria fields...}, turns=N, corrective_prompts=K)

Tokens are never estimated here: no field claims them.
"""

import json
import subprocess
import time


class Recorder:
    def __init__(self, path, route, brief):
        self.path = path
        self.route = route
        self.brief = brief
        self.seq = 0
        with open(path, "w", encoding="utf-8") as fh:
            fh.write(json.dumps({
                "type": "run_start", "route": route, "brief": brief,
                "driver": "model-subagent(same-runtime-model)",
                "tokens": "NOT_RUN",
            }) + "\n")

    def exchange(self, label, tool, req_bytes, resp_bytes, ms, ok):
        self.seq += 1
        with open(self.path, "a", encoding="utf-8") as fh:
            fh.write(json.dumps({
                "type": "exchange", "seq": self.seq, "label": label,
                "tool": tool, "req_bytes": req_bytes, "resp_bytes": resp_bytes,
                "ms": round(ms, 3), "ok": ok,
                "route": self.route, "brief": self.brief,
            }) + "\n")

    def note(self, label, fields):
        with open(self.path, "a", encoding="utf-8") as fh:
            fh.write(json.dumps({
                "type": "note", "label": label, "route": self.route,
                "brief": self.brief, **fields,
            }) + "\n")

    def outcome(self, fields, turns, corrective_prompts=0):
        with open(self.path, "a", encoding="utf-8") as fh:
            fh.write(json.dumps({
                "type": "outcome", "route": self.route, "brief": self.brief,
                "turns_declared_by_driver": turns,
                "corrective_prompts_declared_by_driver": corrective_prompts,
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
        ok = "error" not in resp
        self.rec.exchange(label or method, tool or method, req, len(line), ms, ok)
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
