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

    def test_stdout_redirection_matches_stdout(self):
        expected = generate()
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory) / "sbom.spdx.json"
            with output.open("w", encoding="utf-8") as stream:
                subprocess.check_call(
                    [sys.executable, str(SCRIPT)], cwd=ROOT, stdout=stream
                )
            actual = json.loads(output.read_text())
        # The creation timestamp may legitimately advance by one second.
        for document in (expected, actual):
            document["creationInfo"].pop("created", None)
        self.assertEqual(actual, expected)

    def test_output_path_option_is_rejected(self):
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory) / "escape.json"
            result = subprocess.run(
                [sys.executable, str(SCRIPT), "--output", str(output)],
                cwd=ROOT,
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(result.returncode, 2)
            self.assertIn("unrecognized arguments: --output", result.stderr)
            self.assertFalse(output.exists())


if __name__ == "__main__":
    unittest.main()
