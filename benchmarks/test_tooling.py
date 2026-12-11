#!/usr/bin/env python3
"""Security and correctness tests for benchmarks/tooling.py."""

import unittest
from pathlib import Path
from unittest import mock

import tooling


class ResultPathTests(unittest.TestCase):
    def test_valid_prefix_is_confined_to_results(self):
        path = tooling.result_path("2026-12-11-tooling", "json")
        self.assertEqual(path.parent, tooling.RESULTS)
        self.assertEqual(path.name, "2026-12-11-tooling.json")

    def test_path_traversal_and_absolute_paths_are_rejected(self):
        for prefix in ["../escape", "/tmp/result", "a/b", "a\\b", "", "."]:
            with self.subTest(prefix=prefix):
                with self.assertRaises(SystemExit):
                    tooling.result_path(prefix, "json")

    def test_suffix_is_restricted(self):
        with self.assertRaises(ValueError):
            tooling.result_path("valid", "txt")


class BinaryPolicyTests(unittest.TestCase):
    def test_in_tree_vantyx_paths_are_allowed(self):
        for name in ("release", "debug"):
            path = tooling.ROOT / "target" / name / "vantyx"
            self.assertEqual(tooling.trusted_binary(path), path.resolve())

    def test_external_and_non_vantyx_executables_are_rejected(self):
        for path in [
            Path("/tmp/vantyx"),
            tooling.ROOT / "target" / "release" / "not-vantyx",
        ]:
            with self.subTest(path=path):
                with self.assertRaises(SystemExit):
                    tooling.trusted_binary(path)


class ProcessTests(unittest.TestCase):
    def test_run_uses_an_argument_vector_without_a_shell(self):
        completed = tooling.subprocess.CompletedProcess(["/bin/echo", "a;rm"], 0)
        with mock.patch.object(
            tooling.subprocess, "run", return_value=completed
        ) as run:
            tooling.run(["/bin/echo", "a;rm"])
        command = run.call_args.args[0]
        self.assertEqual(command, ["/bin/echo", "a;rm"])
        self.assertIs(run.call_args.kwargs["shell"], False)


if __name__ == "__main__":
    unittest.main()
