#!/usr/bin/env bash
# OnTrack MCP QA gate (D-118): drives the built ontrack-mcp server
# over stdio with raw JSON-RPC — discover-first, modern era only —
# and asserts on deterministic outputs. This is the same battery the
# cargo wire tests run, packaged as the estate's runnable QA gate.
#
# Usage: scripts/mcp-qa.sh [path-to-ontrack-mcp-binary]
# Exit: 0 = all checks pass, 1 = a check failed, 2 = setup error.
set -euo pipefail

BIN="${1:-}"
if [[ -z "$BIN" ]]; then
  ROOT="$(cd "$(dirname "$0")/../../.." && pwd)"
  (cd "$ROOT" && cargo build -p ontrack-mcp --quiet)
  BIN="$ROOT/target/debug/ontrack-mcp"
fi
[[ -x "$BIN" ]] || { echo "QA-SETUP-FAIL: no binary at $BIN" >&2; exit 2; }

python3 - "$BIN" <<'PYEOF'
import json, subprocess, sys

bin_path = sys.argv[1]
proc = subprocess.Popen([bin_path, "serve-stdio"],
                        stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                        text=True)
failures = []
def check(name, cond, detail=""):
    print(("PASS " if cond else "FAIL ") + name + (f" — {detail}" if detail and not cond else ""))
    if not cond:
        failures.append(name)

_id = 0
def rpc(method, params):
    global _id
    _id += 1
    frame = {"jsonrpc": "2.0", "id": _id, "method": method, "params": params}
    proc.stdin.write(json.dumps(frame) + "\n"); proc.stdin.flush()
    while True:
        line = proc.stdout.readline()
        if not line:
            raise RuntimeError(f"server closed the wire during {method}")
        msg = json.loads(line)
        if msg.get("id") == _id:
            return msg

META = {
    "io.modelcontextprotocol/protocolVersion": "2026-07-28",
    "io.modelcontextprotocol/clientInfo": {"name": "ontrack-mcp-qa", "version": "2.0.0"},
    "io.modelcontextprotocol/clientCapabilities": {},
}

# 1. Discover: modern era only.
r = rpc("server/discover", {"_meta": META})
versions = r.get("result", {}).get("supportedVersions")
check("discover advertises 2026-07-28 only", versions == ["2026-07-28"], str(versions))

# 2. Tool inventory.
r = rpc("tools/list", {"_meta": META})
names = [t["name"] for t in r.get("result", {}).get("tools", [])]
check("tool inventory", names == ["app_status", "distance_matrix", "export_route_csv",
                                  "geocode_stops", "optimize_route", "parse_stop_file"],
      str(names))

STOPS = [
    {"address": "Depot", "lat": 0.0, "lng": 0.0},
    {"address": "North", "lat": 1.0, "lng": 0.0},
    {"address": "East", "lat": 0.0, "lng": 1.0},
    {"address": "Corner", "lat": 1.0, "lng": 1.0},
]

def call(name, args):
    return rpc("tools/call", {"_meta": META, "name": name, "arguments": args})

def structured(result):
    if "structuredContent" in result:
        return result["structuredContent"]
    return json.loads(result["content"][0]["text"])

# 3. Deterministic route optimization, twice — byte-identical.
a = structured(call("optimize_route", {"stops": STOPS, "backend": "haversine"})["result"])
b = structured(call("optimize_route", {"stops": STOPS, "backend": "haversine"})["result"])
check("optimize_route deterministic", a == b)
check("route starts at depot, visits all stops",
      a["ordered_indices"][0] == 0 and sorted(a["ordered_indices"]) == [0, 1, 2, 3],
      str(a["ordered_indices"]))
check("route cost is three unit legs (~333568 m)",
      abs(a["total_cost"] - 333567.84) < 100.0, str(a["total_cost"]))

# 4. Legacy initialize refused with -32022.
r = rpc("initialize", {"protocolVersion": "2025-06-18", "capabilities": {},
                       "clientInfo": {"name": "legacy", "version": "1"}})
check("legacy initialize refused (-32022)",
      r.get("error", {}).get("code") == -32022, json.dumps(r.get("error")))

# 5. Invalid coordinates refused as a typed error, server unharmed.
r = call("optimize_route", {"stops": [{"address": "X", "lat": 999.0, "lng": 0.0}]})
check("invalid latitude refused", "error" in r, json.dumps(r)[:120])
r = rpc("server/discover", {"_meta": META})
check("server healthy after refusals", "result" in r)

proc.stdin.close(); proc.terminate()
print("QA GATE:", "PASS" if not failures else f"FAIL ({len(failures)} checks)")
sys.exit(0 if not failures else 1)
PYEOF
