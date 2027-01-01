"""Query OSV for the locked build graph of one supported target, excluding inactive optional crates."""
import json
import subprocess
import sys
import time
import urllib.request

tree = subprocess.check_output([
    "cargo", "tree", "--locked", "--target", sys.argv[1], "--edges", "normal,build",
    "--prefix", "none", "--format", "{p}",
], text=True)
packages = sorted({tuple(line.split()[:2]) for line in tree.splitlines() if not line.startswith("isds-schranka ")})
if not packages:
    raise SystemExit("No dependencies found")
queries = [
    {"package": {"name": name, "ecosystem": "crates.io"}, "version": version.removeprefix("v")}
    for name, version in packages
]
request = urllib.request.Request(
    "https://api.osv.dev/v1/querybatch", data=json.dumps({"queries": queries}).encode(),
    headers={"Content-Type": "application/json"},
)
for attempt in range(3):
    try:
        with urllib.request.urlopen(request, timeout=30) as response:
            results = json.load(response)["results"]
        break
    except OSError:
        if attempt == 2:
            raise
        time.sleep(2 ** attempt)

def informational(vuln_id: str) -> str | None:
    """RustSec "unmaintained"/"unsound"-style notices carry no vulnerability; report them without failing."""
    with urllib.request.urlopen(f"https://api.osv.dev/v1/vulns/{vuln_id}", timeout=30) as response:
        detail = json.load(response)
    kinds = {(a.get("database_specific") or {}).get("informational") for a in detail.get("affected", [])}
    kinds |= {(detail.get("database_specific") or {}).get("informational")}
    kinds.discard(None)
    return ",".join(sorted(kinds)) or None


found = False
for (name, version), result in zip(packages, results, strict=True):
    for advisory in result.get("vulns", []):
        kind = informational(advisory["id"])
        if kind:
            print(f"warning: {name} {version} {advisory['id']} ({kind})")
            continue
        found = True
        print(name, version, advisory["id"])
print(f"Checked {len(packages)} dependencies for {sys.argv[1]}")
sys.exit(int(found))
