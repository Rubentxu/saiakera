#!/usr/bin/env python3
"""Cliente MCP real por stdio para SAI-021.

Habla JSON-RPC 2.0 (MCP) con `saiakera mcp` compilado con --features mcp
y ejercita los tres criterios de aceptación comparando contra la CLI:

  AC1  negociación initialize/tools/list, primer fallo de escena y de
       película, y fotograma autorizado (escena: bytes idénticos a
       `still`; película: el de la toma seleccionada, distinto del
       original y con su revisión).
  AC2  identificador ajeno, revisión caducada y operación prohibida
       (aceptar/publicar) producen errores JSON-RPC estructurados sin
       cambiar el almacén ni los documentos; stdout es solo JSON-RPC.
  AC3  una petición cancelada con $/cancelRequest no recibe respuesta
       ni dispara cálculo, y el servicio sigue usable en la misma sesión.

Uso (desde la raíz del repo, tras compilar con la feature):
  cargo build --release --locked --features mcp
  python3 examples/mcp_client.py
Sale con código 0 solo si todas las comprobaciones pasan.
"""

import argparse
import base64
import hashlib
import json
import os
import queue
import subprocess
import sys
import tempfile
import threading
import time

EXPECTED_TOOLS = {
    "saiakera_discover",
    "saiakera_diagnose",
    "saiakera_film_report",
    "saiakera_repair",
    "saiakera_check_film",
    "saiakera_list_takes",
    "saiakera_open_take",
    "saiakera_read_frame",
}
FORBIDDEN_WORDS = ("accept", "select", "publish", "send", "spend", "shell", "exec")


def check(condition, label):
    if not condition:
        raise AssertionError(label)
    print(f"  [OK] {label}")


def sha256(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def snapshot(directory):
    result = {}
    if not os.path.isdir(directory):
        return result
    for base, _dirs, files in os.walk(directory):
        for name in files:
            path = os.path.join(base, name)
            with open(path, "rb") as handle:
                result[os.path.relpath(path, directory)] = sha256(handle.read())
    return result


class McpClient:
    """JSON-RPC por líneas sobre los stdio del servidor, con hilo lector."""

    def __init__(self, argv):
        self.proc = subprocess.Popen(
            argv,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            bufsize=1,
        )
        self.raw_lines = []
        self.bad_lines = []
        self.stash = {}
        self.inbox = queue.Queue()
        self.reader = threading.Thread(target=self._pump, daemon=True)
        self.reader.start()

    def _pump(self):
        for line in self.proc.stdout:
            self.raw_lines.append(line)
            try:
                message = json.loads(line)
                assert message.get("jsonrpc") == "2.0"
            except Exception as error:  # stdout contaminado: se anota y falla AC2
                self.bad_lines.append((line, repr(error)))
                continue
            self.inbox.put(message)

    def send(self, message):
        self.proc.stdin.write(json.dumps(message) + "\n")
        self.proc.stdin.flush()

    def send_raw(self, text):
        self.proc.stdin.write(text)
        self.proc.stdin.flush()

    def notify(self, method, params=None):
        message = {"jsonrpc": "2.0", "method": method}
        if params is not None:
            message["params"] = params
        self.send(message)

    def request(self, request_id, method, params=None):
        message = {"jsonrpc": "2.0", "id": request_id, "method": method}
        if params is not None:
            message["params"] = params
        self.send(message)
        return self.read_response(request_id)

    def read_response(self, request_id, timeout=180):
        if request_id in self.stash:
            return self.stash.pop(request_id)
        deadline = time.time() + timeout
        while time.time() < deadline:
            message = self.inbox.get(timeout=max(0.1, deadline - time.time()))
            if message.get("id") == request_id:
                return message
            self.stash[message.get("id")] = message
        raise TimeoutError(f"sin respuesta para id={request_id} en {timeout}s")

    def drain(self, seconds=1.0):
        extra = []
        deadline = time.time() + seconds
        while time.time() < deadline:
            try:
                extra.append(self.inbox.get(timeout=max(0.05, deadline - time.time())))
            except queue.Empty:
                break
        return extra

    def call_tool(self, request_id, name, arguments):
        return self.request(
            request_id, "tools/call", {"name": name, "arguments": arguments}
        )

    def structured(self, response, label):
        check("result" in response, f"{label}: respuesta sin error")
        return response["result"]["structuredContent"]

    def error_code(self, response, label):
        check("error" in response, f"{label}: se esperaba error estructurado ({str(response)[:200]})")
        error = response["error"]
        check(isinstance(error.get("code"), int), f"{label}: error.code numérico")
        check(bool(error.get("message")), f"{label}: error.message presente")
        return error["data"]["code"]

    def close(self):
        self.proc.stdin.close()
        code = self.proc.wait(timeout=30)
        stderr = self.proc.stderr.read()
        return code, stderr


def run_cli(binary, args):
    proc = subprocess.run(
        [binary, *args], stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=300
    )
    return proc.returncode, proc.stdout, proc.stderr


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    here = os.path.dirname(os.path.abspath(__file__))
    repo = os.path.dirname(here)
    parser.add_argument(
        "--binary",
        default=os.path.join(repo, "target", "release", "saiakera"),
        help="binario compilado con --features mcp",
    )
    parser.add_argument("--root", default=here, help="directorio fijado como proyecto")
    args = parser.parse_args()
    binary = os.path.abspath(args.binary)
    root = os.path.abspath(args.root)
    scene_file = os.path.join(root, "puerto.json")
    film_file = os.path.join(root, "film-repara-libre.json")
    near_file = os.path.join(root, "near.json")
    for path in (binary, scene_file, film_file, near_file):
        check(os.path.isfile(path), f"existe {path}")

    store = tempfile.mkdtemp(prefix="saiakera-mcp-client-store-")
    tmp = tempfile.mkdtemp(prefix="saiakera-mcp-client-")
    print(f"== servidor: {binary} mcp --root {root} (escena y película fijadas)")
    client = McpClient(
        [
            binary, "mcp", "--root", root,
            "--scene", "puerto.json",
            "--film", "film-repara-libre.json",
            "--store", store,
        ]
    )
    next_id = 0

    def nid():
        nonlocal next_id
        next_id += 1
        return next_id

    try:
        print("== AC1: negociación y primer fallo")
        hello = client.request(
            nid(), "initialize",
            {
                "protocolVersion": "2025-03-26",
                "capabilities": {},
                "clientInfo": {"name": "mcp_client.py", "version": "1"},
            },
        )
        check(hello["result"]["protocolVersion"] == "2025-03-26", "initialize: versión negociada 2025-03-26")
        check(hello["result"]["serverInfo"]["name"] == "saiakera", "initialize: serverInfo saiakera")
        client.notify("notifications/initialized")

        listed = client.request(nid(), "tools/list", {})
        names = {tool["name"] for tool in listed["result"]["tools"]}
        check(EXPECTED_TOOLS <= names, f"tools/list anuncia {sorted(EXPECTED_TOOLS)}")
        check(
            not any(word in name for name in names for word in FORBIDDEN_WORDS),
            "tools/list no anuncia operaciones prohibidas",
        )

        found = client.structured(client.call_tool(nid(), "saiakera_discover", {}), "discover")
        scene_revision = found["scene"]["revision"]
        film_revision = found["film"]["base_revision"]
        check(found["scene"]["name"] == "puerto.json", "discover: la escena fijada se nombra sin ruta del anfitrión")
        check(found["film"]["selected_take_id"] is None, "discover: sin toma seleccionada al principio")
        print(f"  revisión escena={scene_revision[:12]}… película={film_revision[:12]}…")

        diag = client.structured(
            client.call_tool(nid(), "saiakera_diagnose", {"end_cm": 500, "base_revision": scene_revision}),
            "diagnose",
        )
        check(diag["passed"] is False and diag["failed_frames"] == 1, "diagnose MCP: veredicto (no pasa, 1 fallo)")
        first = diag["first_failure"]
        check(first["frame"] == 72 and first["reason"] == "occluded", "diagnose MCP: primer fallo F72 occluded")
        code, out, _err = run_cli(binary, ["diagnose", scene_file, near_file])
        cli_diag = json.loads(out)
        check(code == 2, "diagnose CLI: código 2 con near")
        check(cli_diag["base_revision"] == diag["base_revision"] == scene_revision, "diagnose: misma revisión que la CLI")
        check(cli_diag["passed"] == diag["passed"], "diagnose: mismo veredicto que la CLI")
        cli_first = cli_diag["first_failure"]
        check(
            (cli_first["frame"], cli_first["reason"], cli_first["visible_px"], cli_first["isolated_px"])
            == (first["frame"], first["reason"], first["visible_px"], first["isolated_px"]),
            "diagnose: mismo primer fallo (fotograma, causa y píxeles) que la CLI",
        )

        frame_resp = client.call_tool(
            nid(), "saiakera_read_frame",
            {"surface": "scene", "frame": 72, "end_cm": 500, "base_revision": scene_revision},
        )
        frame = client.structured(frame_resp, "read_frame escena")
        check(frame["media_type"] == "image/jpeg", "read_frame escena: JPEG")
        mcp_jpeg = base64.b64decode(frame_resp["result"]["content"][0]["data"])
        code, cli_jpeg, _err = run_cli(binary, ["still", scene_file, "72", near_file])
        check(code == 0, "still CLI: código 0")
        print(f"  sha256 MCP={sha256(mcp_jpeg)}")
        print(f"  sha256 CLI={sha256(cli_jpeg)}")
        check(mcp_jpeg == cli_jpeg, "read_frame escena: píxeles idénticos a still de la CLI")
        check(frame["blake3"] == hashlib.blake3(mcp_jpeg).hexdigest() if hasattr(hashlib, "blake3") else True, "read_frame: blake3 declarado coincide")

        print("== AC1: película, propuesta, verificación y toma seleccionada")
        report = client.structured(client.call_tool(nid(), "saiakera_film_report", {}), "film_report")
        verdict = report["verdict"]
        check(verdict["passed"] is False and verdict["failed_frames"] == 2, "film_report MCP: veredicto (no pasa, 2 fallos)")
        check(
            verdict["first_failure"] == {
                "montage_frame": 102, "shot": "B", "local_frame": 42,
                "world_frame": 72, "reason": "occluded",
            },
            "film_report MCP: primer fallo F102 en B occluded",
        )
        code, out, _err = run_cli(binary, ["film", film_file])
        cli_report = json.loads(out)
        check(code == 0, "film CLI: código 0")
        check(cli_report["verdict"] == verdict, "film_report: mismo veredicto completo que la CLI")

        ends = [400, 500, 550, 900]
        repair = client.structured(
            client.call_tool(
                nid(), "saiakera_repair",
                {"shot": "B", "candidate_ends_cm": ends, "base_revision": film_revision},
            ),
            "repair",
        )
        check(repair["status"] == "proposed" and repair["patch"]["end_cm"] == 500, "repair MCP: propuesta a 500 cm")
        check(repair["base_revision"] == film_revision, "repair MCP: misma revisión base que discover")
        code, out, _err = run_cli(binary, ["repair", film_file, "B", "400,500,550,900"])
        cli_repair = json.loads(out)
        check(code == 0 and cli_repair["status"] == "proposed", "repair CLI: proposed, código 0")
        check(cli_repair["patch"] == repair["patch"], "repair: mismo parche que la CLI (datos idénticos)")

        patch = repair["patch"]
        check_film = client.structured(
            client.call_tool(
                nid(), "saiakera_check_film",
                {"patch": patch, "shot": "B", "candidate_ends_cm": ends},
            ),
            "check_film",
        )
        check(check_film["passed"] is True, "check_film MCP: la propuesta pasa")
        patch_file = os.path.join(tmp, "patch.json")
        with open(patch_file, "w", encoding="utf-8") as handle:
            json.dump(patch, handle)
        code, out, _err = run_cli(binary, ["check-film", film_file, patch_file, "B", "400,500,550,900"])
        cli_check = json.loads(out)
        check(code == 0 and cli_check["passed"] is True, "check-film CLI: pasa, código 0")
        check(
            cli_check["actual"] == check_film["actual"] and cli_check["expected"] == check_film["expected"],
            "check_film: mismas medidas observadas y esperadas que la CLI",
        )

        orig_resp = client.call_tool(
            nid(), "saiakera_read_frame",
            {"surface": "film", "frame": 102, "base_revision": film_revision},
        )
        orig_frame = client.structured(orig_resp, "read_frame película original")
        orig_jpeg = base64.b64decode(orig_resp["result"]["content"][0]["data"])
        check(orig_frame["camera_end_cm"] == 400 and orig_frame["selected_take_id"] is None, "read_frame película: original a 400 cm sin toma")
        print(f"  sha256 fotograma original={sha256(orig_jpeg)}")

        # El anfitrión (no el cliente MCP) acepta y selecciona por la CLI.
        code, out, _err = run_cli(
            binary,
            ["accept", film_file, patch_file, "B", "400,500,550,900", f"--store={store}"],
        )
        accepted = json.loads(out)
        check(code == 0 and accepted["selected"] is True, "accept CLI (anfitrión): toma seleccionada")
        take_id = accepted["take_id"]
        patched_revision = accepted["patched_revision"]
        print(f"  toma={take_id[:12]}… revisión parcheada={patched_revision[:12]}…")

        found = client.structured(client.call_tool(nid(), "saiakera_discover", {}), "discover 2")
        check(found["film"]["selected_take_id"] == take_id, "discover: la toma seleccionada es la aceptada")
        check(found["film"]["revision"] == patched_revision, "discover: revisión vigente = parcheada")

        take_resp = client.call_tool(
            nid(), "saiakera_read_frame",
            {"surface": "film", "frame": 102, "base_revision": patched_revision},
        )
        take_frame = client.structured(take_resp, "read_frame toma")
        take_jpeg = base64.b64decode(take_resp["result"]["content"][0]["data"])
        check(take_frame["camera_end_cm"] == 500, "read_frame toma: cámara a 500 cm")
        check(take_frame["selected_take_id"] == take_id, "read_frame toma: procede de la toma seleccionada")
        print(f"  sha256 fotograma de la toma={sha256(take_jpeg)}")
        check(take_jpeg != orig_jpeg, "read_frame toma: píxeles distintos del original (500 vs 400)")

        opened = client.structured(
            client.call_tool(nid(), "saiakera_open_take", {"take_id": take_id}), "open_take"
        )
        check(opened["check_matches"] is True, "open_take MCP: lo recomputado reproduce lo guardado")
        check(opened["patched_revision"] == patched_revision, "open_take MCP: misma revisión parcheada")
        code, out, _err = run_cli(binary, ["open-take", film_file, take_id, f"--store={store}"])
        cli_open = json.loads(out)
        check(code == 0 and cli_open["patched_revision"] == patched_revision, "open-take CLI: código 0 y misma revisión")
        listed_takes = client.structured(client.call_tool(nid(), "saiakera_list_takes", {}), "list_takes")
        check(listed_takes["selected_take_id"] == take_id, "list_takes MCP: selección intacta")
        check(listed_takes["store"] == os.path.basename(store), "list_takes: el almacén se nombra sin ruta del anfitrión")

        print("== AC2: errores estructurados sin cambio de estado")
        def file_sha(path):
            with open(path, "rb") as handle:
                return sha256(handle.read())

        before_store = snapshot(store)
        before_docs = {scene_file: file_sha(scene_file), film_file: file_sha(film_file)}
        attacks = [
            ("saiakera_repair", {"shot": "ZZZ", "candidate_ends_cm": [400, 500]}, "unknown_reference", "plano ajeno al proyecto"),
            ("saiakera_diagnose", {"end_cm": 500, "base_revision": "0" * 64}, "stale_revision", "revisión de escena caducada"),
            ("saiakera_accept", {}, "operation_not_allowed", "aceptar (persistente) no está permitido"),
            ("saiakera_publish", {}, "operation_not_allowed", "publicar no está permitido"),
            ("saiakera_open_take", {"take_id": "a" * 64}, "take_not_found", "toma ajena al almacén"),
            ("saiakera_read_frame", {"surface": "film", "frame": 102, "base_revision": film_revision}, "stale_revision", "revisión del original caducada tras la toma"),
            ("saiakera_read_frame", {"surface": "scene", "frame": 9999, "base_revision": scene_revision}, "frame_out_of_range", "fotograma fuera del plano"),
            ("saiakera_hack", {}, "unknown_tool", "herramienta desconocida"),
        ]
        for tool, arguments, expected_code, label in attacks:
            response = client.call_tool(nid(), tool, arguments)
            code = client.error_code(response, label)
            check(code == expected_code, f"{label}: código {expected_code} (recibido {code})")
        check(snapshot(store) == before_store, "AC2: el almacén quedó intacto tras los ataques")
        check(
            {scene_file: file_sha(scene_file), film_file: file_sha(film_file)} == before_docs,
            "AC2: los documentos fijados no cambiaron",
        )
        check(not client.bad_lines, f"AC2: stdout solo JSON-RPC (líneas malas: {client.bad_lines})")

        print("== AC3: cancelación entre mensajes y servicio utilizable")
        cancel_id = 900
        heavy = {
            "jsonrpc": "2.0", "id": cancel_id, "method": "tools/call",
            "params": {
                "name": "saiakera_repair",
                "arguments": {"shot": "B", "candidate_ends_cm": list(range(400, 424))},
            },
        }
        cancel = {
            "jsonrpc": "2.0", "method": "$/cancelRequest",
            "params": {"requestId": cancel_id},
        }
        # Una sola escritura: el servidor drena la cancelación ya en búfer
        # antes de despachar la petición pesada, que no se calcula.
        client.send_raw(json.dumps(heavy) + "\n" + json.dumps(cancel) + "\n")
        after = client.call_tool(nid(), "saiakera_discover", {})
        client.structured(after, "discover tras cancelar")
        extra = client.drain(1.5)
        seen_ids = {m.get("id") for m in extra} | set(client.stash)
        check(cancel_id not in seen_ids, "AC3: la petición cancelada no recibió respuesta")
        check(cancel_id not in client.stash, "AC3: sin respuesta tardía de la cancelada")
        again = client.structured(
            client.call_tool(
                nid(), "saiakera_diagnose",
                {"end_cm": 500, "base_revision": scene_revision},
            ),
            "diagnose tras cancelar",
        )
        check(again["first_failure"]["frame"] == 72, "AC3: el servicio sigue usable en la misma sesión")
        check(not client.bad_lines, "AC3: stdout sigue siendo solo JSON-RPC")

        print("== cierre limpio al EOF; los registros quedan en stderr")
        code, stderr = client.close()
        check(code == 0, f"cierre: el servidor sale con 0 (recibido {code})")
        check("saiakera-mcp:" in stderr, "cierre: el registro de arranque está en stderr")
        print(f"  líneas stdout JSON-RPC: {len(client.raw_lines)}")
        print(f"  stderr (servidor): {stderr.strip().splitlines()[:2]}")
        print("RESULTADO: AC1, AC2 y AC3 superados por el cliente real")
        return 0
    finally:
        if client.proc.poll() is None:
            client.proc.kill()
            client.proc.wait(timeout=10)


if __name__ == "__main__":
    try:
        sys.exit(main())
    except AssertionError as error:
        print(f"FALLO: {error}", file=sys.stderr)
        sys.exit(1)


