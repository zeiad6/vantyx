#!/usr/bin/env python3
"""Offline validation for the dependency-free SBOM generator."""

import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SCRIPT = ROOT / "tools" / "sbom.py"


def generate(*arguments: str) -> dict:
    output = subprocess.check_output(
        [sys.executable, str(SCRIPT), *arguments], cwd=ROOT, text=True
    )
    return json.loads(output)


class SbomTests(unittest.TestCase):
    def test_document_structure_and_root_package(self):
        document = generate()
        self.assertEqual(document["spdxVersion"], "SPDX-2.3")
        self.assertEqual(document["dataLicense"], "CC0-1.0")
        self.assertEqual(document["SPDXID"], "SPDXRef-DOCUMENT")
        self.assertTrue(document["documentNamespace"].startswith("https://"))
        packages = document["packages"]
        self.assertEqual(len(packages), 1)
        package = packages[0]
        self.assertEqual(package["name"], "vantyx")
        self.assertEqual(package["versionInfo"], "0.1.0")
        self.assertEqual(package["licenseDeclared"], "MIT")
        self.assertEqual(package["licenseConcluded"], "MIT")
        self.assertFalse(package["filesAnalyzed"])
        relationship = document["relationships"][0]
        self.assertEqual(relationship["relationshipType"], "DESCRIBES")
        self.assertEqual(relationship["relatedSpdxElement"], package["SPDXID"])

    def test_output_file_matches_stdout(self):
        expected = generate()
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory) / "sbom.spdx.json"
            subprocess.check_call(
                [sys.executable, str(SCRIPT), "--output", str(output)], cwd=ROOT
            )
            actual = json.loads(output.read_text())
        # The creation timestamp may legitimately advance by one second.
        for document in (expected, actual):
            document["creationInfo"].pop("created", None)
        self.assertEqual(actual, expected)


if __name__ == "__main__":
    unittest.main()
