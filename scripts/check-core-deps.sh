#!/usr/bin/env bash
# tracker-core is the domain and depends on `std` only
# (docs/architecture.md, "Layers and the dependency rule"). This fails when its
# manifest names any dependency: normal, dev or build, optional or for one
# platform. There are none today.
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."

cargo metadata --no-deps --format-version=1 | python3 -I -c '
import json, sys

packages = json.load(sys.stdin)["packages"]
core = [p for p in packages if p["name"] == "tracker-core"]
if len(core) != 1:
    sys.exit("FAIL: no package named tracker-core in the workspace")
found = [
    "  {} ({})".format(d["name"], d["kind"] or "normal")
    for d in core[0]["dependencies"]
]
if found:
    sys.exit("FAIL: tracker-core may have no dependencies, and has:\n"
             + "\n".join(found)
             + "\nPut the code that needs one in tracker-app, behind a trait of the core.")
print("OK: tracker-core has no dependencies.")
'
