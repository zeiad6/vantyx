#!/usr/bin/env python3
"""Generate a small, honest SPDX 2.3 document from Cargo metadata.

Only the standard library is used. The generated document records the packages
reported by `cargo metadata --no-deps`; it is not a vulnerability or quality
attestation and does not claim that generated binaries are reproducible.
"""

from __future__ import annotations

import argparse
import datetime as dt
import hashlib
import json
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SPDX_LICENSE_IDS = {
    "Apache-2.0": "Apache-2.0",
    "Apache-2.0 OR MIT": "Apache-2.0 OR MIT",
    "MIT": "MIT",
    "MIT OR Apache-2.0": "MIT OR Apache-2.0",
}


def cargo_metadata() -> dict:
    output = subprocess.check_output(
        ["cargo", "metadata", "--format-version", "1", "--no-deps"],
        cwd=ROOT,
        text=True,
    )
    return json.loads(output)


def package_record(package: dict) -> dict:
    name = package["name"]
    license_name = package.get("license") or "NOASSERTION"
    license_id = SPDX_LICENSE_IDS.get(license_name, "NOASSERTION")
    repository = package.get("repository") or "NOASSERTION"
    return {
        "SPDXID": f"SPDXRef-Package-{name}",
        "name": name,
        "versionInfo": package["version"],
        "downloadLocation": repository if repository != "NOASSERTION" else "NOASSERTION",
        "filesAnalyzed": False,
        "licenseConcluded": license_id,
        "licenseDeclared": license_id,
        "copyrightText": "Zeidex",
        "comment": "Cargo package metadata; files are not individually analyzed.",
    }


def build_document() -> dict:
    metadata = cargo_metadata()
    packages = sorted(
        (package_record(package) for package in metadata["packages"]),
        key=lambda package: package["name"],
    )
    if not packages:
        raise SystemExit("error: Cargo metadata contains no packages")
    encoded = json.dumps(metadata, sort_keys=True, separators=(",", ":")).encode("utf-8")
    digest = hashlib.sha256(encoded).hexdigest()
    root_name = packages[0]["name"]
    return {
        "spdxVersion": "SPDX-2.3",
        "dataLicense": "CC0-1.0",
        "SPDXID": "SPDXRef-DOCUMENT",
        "name": f"{root_name}-cargo-sbom",
        "documentNamespace": f"https://github.com/zeiad6/vantyx/sbom/{digest}",
        "creationInfo": {
            "created": dt.datetime.now(dt.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
            "creators": ["Tool: vantyx-sbom.py"],
        },
        "packages": packages,
        "relationships": [
            {
                "spdxElementId": "SPDXRef-DOCUMENT",
                "relatedSpdxElement": package["SPDXID"],
                "relationshipType": "DESCRIBES",
            }
            for package in packages
        ],
    }


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", help="write SPDX JSON to this path instead of stdout")
    args = parser.parse_args()
    document = build_document()
    rendered = json.dumps(document, indent=2) + "\n"
    if args.output:
        output = Path(args.output)
        output.parent.mkdir(parents=True, exist_ok=True)
        output.write_text(rendered, encoding="utf-8")
    else:
        sys.stdout.write(rendered)
    return 0


if __name__ == "__main__":
    sys.exit(main())
