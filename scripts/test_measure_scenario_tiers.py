import contextlib
import copy
import io
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from scripts import measure_scenario_tiers as scenario


def synthetic_receipt(tiers):
    target = "aarch64-apple-darwin"
    data = {
        "schema": scenario.SCHEMA,
        "inputs": scenario.input_record(tiers, target, "1.100.0"),
        "wasm_tools": dict.fromkeys(scenario.WASM_TOOLS, "1.0.0"),
        "tiers": {},
        "svg_delta": {"compact_bytes": 10, "parity_bytes": 20},
    }
    for tier in tiers:
        artifact = scenario.NOT_MEASURED
        if tier.web_profile:
            artifact = {"raw_bytes": 20, "stripped_bytes": 15, "gzip_bytes": 12, "brotli_bytes": 10, "sha256": "0" * 64}
        data["tiers"][tier.name] = {
            "recipe": tier.recipe(target),
            "dependencies": {
                "runtime_crates": 3, "normal_crates": 4, "normal_build_crates": 5, "third_party_runtime_crates": 2,
                "runtime_licenses": ["MIT OR Apache-2.0"],
                "normal_build_licenses": ["MIT OR Apache-2.0"],
                "forbidden_deps": dict.fromkeys(scenario.FORBIDDEN, False),
            },
            "artifact": artifact,
            "latency": {
                case.key: {"cold_median_ns": 100_000, "warm_median_ns": 20_000, "warm_p95_ns": 40_000}
                for case in tier.cases
            },
        }
    return data


def synthetic_secrets():
    return (
        "/".join(("", "Users", "alice", "diagram.svg")),
        "/".join(("", "home", "test-user", "work")),
        "C" + r":\Users\test-user\work",
        "$" + "AGENT" + "_SCRATCH",
        ".".join(("192", "168", "1", "5")),
        ":".join(("fd12", "", "3456")),
        ".".join(("synthetic-build-host", "local")),
        "hostname=" + "synthetic-build-host",
        "ssh " + "synthetic-ssh-alias",
        "test-user" + "@" + "synthetic-build-host",
    )


class ScenarioTierTests(unittest.TestCase):
    def setUp(self):
        self.tiers = scenario.scenarios()
        self.receipt = synthetic_receipt(self.tiers)

    def test_schema_requires_current_inputs_and_exact_fields(self):
        scenario.validate(self.receipt, self.tiers)
        self.receipt["inputs"]["corpus_sha256"] = "1" * 64
        with self.assertRaisesRegex(scenario.ScenarioError, "Input digest is stale"):
            scenario.validate(self.receipt, self.tiers)
        self.receipt = synthetic_receipt(self.tiers)
        self.receipt["extra"] = 1
        with self.assertRaisesRegex(scenario.ScenarioError, "Invalid fields for receipt"):
            scenario.validate(self.receipt, self.tiers)

    def test_invalid_counts_and_missing_cases_fail_validation(self):
        first = self.tiers[0].name
        self.receipt["tiers"][first]["dependencies"]["runtime_crates"] = True
        with self.assertRaisesRegex(scenario.ScenarioError, "Invalid dependency counts"):
            scenario.validate(self.receipt, self.tiers)
        self.receipt = synthetic_receipt(self.tiers)
        self.receipt["tiers"][first]["latency"].clear()
        with self.assertRaisesRegex(scenario.ScenarioError, "Invalid fields for latency"):
            scenario.validate(self.receipt, self.tiers)

    def test_duplicate_json_keys_are_rejected(self):
        with self.assertRaisesRegex(scenario.ScenarioError, "Duplicate JSON key"):
            scenario.load_json('{"schema": "first", "schema": "second"}')

    def test_markdown_is_deterministic_with_reordered_json(self):
        markdown = scenario.render_markdown(self.receipt)
        reordered = json.loads(json.dumps(self.receipt, sort_keys=True))
        self.assertEqual(markdown, scenario.render_markdown(reordered))
        self.assertIn("## Do I need Mermaid v12 Parity?", markdown)
        self.assertIn("## Decision matrix (Output × Input)", markdown)
        self.assertIn("## Feature support by mode", markdown)
        self.assertIn("## Representative latency", markdown)
        self.assertIn("Compact SVG was 10 bytes and Parity SVG was 20 bytes", markdown)
        for tier in self.tiers:
            self.assertIn(tier.name, markdown)
        scenario.privacy_scan(markdown)

    def test_privacy_scanner_rejects_local_identifiers_and_addresses(self):
        for index, secret in enumerate(synthetic_secrets()):
            with self.subTest(case=index):
                with self.assertRaisesRegex(scenario.ScenarioError, "Privacy audit") as failure:
                    scenario.privacy_scan(f"Measured at `{secret}`")
                self.assertNotIn(secret, str(failure.exception))
        scenario.privacy_scan('Cargo.toml enables svg.profile on Rust 1.100.0.')

    def test_licenses_are_observed_normalized_and_sorted(self):
        expressions = scenario.extract_licenses([
            {"license": "MIT/Apache-2.0"}, {"license": "MIT OR Apache-2.0"},
            {"license": "(MIT OR Apache-2.0) AND Unicode-3.0"},
            {"license": None},
        ])
        self.assertEqual(expressions, ["(MIT OR Apache-2.0) AND Unicode-3.0", "MIT OR Apache-2.0", "UNDECLARED"])
        self.assertEqual(scenario.license_terms(expressions), {"MIT", "Apache-2.0", "Unicode-3.0", "UNDECLARED"})

    def test_cargo_tree_distinguishes_registry_and_local_package_ids(self):
        metadata = {"packages": [
            {"id": "local", "name": "sample", "version": "1.0.0", "source": None,
             "manifest_path": "workspace/sample/Cargo.toml"},
            {"id": "registry", "name": "sample", "version": "1.0.0", "source": "registry+example",
             "manifest_path": "registry/sample/Cargo.toml"},
        ]}
        tree = "sample v1.0.0 (workspace/sample)\nsample v1.0.0\nsample v1.0.0 (*)\n"
        self.assertEqual(set(scenario.tree_packages(tree, scenario.package_index(metadata))), {"local", "registry"})

    def test_cli_check_passes_and_detects_mismatch_and_secrets(self):
        with tempfile.TemporaryDirectory() as directory:
            receipt = Path(directory) / "receipt.json"
            markdown = Path(directory) / "tiers.md"
            args = ["--check", "--json", str(receipt), "--md", str(markdown)]
            receipt.write_text(json.dumps(self.receipt), encoding="utf-8")
            generated = scenario.render_markdown(self.receipt).encode("utf-8")
            markdown.write_bytes(generated)
            with contextlib.redirect_stdout(io.StringIO()):
                self.assertEqual(scenario.main(args), 0)

            def error_message(extra_args=()):
                logs = io.StringIO()
                with contextlib.redirect_stderr(logs):
                    self.assertEqual(scenario.main([*args, *extra_args]), 1)
                return logs.getvalue()

            markdown.write_bytes(generated + b"\n")
            self.assertIn("Markdown differs", error_message())
            markdown.write_bytes(generated + synthetic_secrets()[4].encode())
            self.assertIn("Privacy audit", error_message())
            markdown.write_bytes(generated)

            closures = {tier: row["dependencies"] for tier, row in self.receipt["tiers"].items()}
            with patch.object(scenario, "collect_closures", return_value=(closures, {})), contextlib.redirect_stdout(io.StringIO()):
                self.assertEqual(scenario.main([*args, "--check-closures"]), 0)
            first = self.tiers[0].name
            closures[first] = dict(closures[first], third_party_runtime_crates=1)
            with patch.object(scenario, "collect_closures", return_value=(closures, {})):
                self.assertIn("Cargo closure changed", error_message(("--check-closures",)))

            # A JSON escape can hide a marker from a raw text scan. Audit decoded values too.
            secret = synthetic_secrets()[0]
            encoded = json.dumps(dict(self.receipt, leaked=secret)).replace("/", r"\u002f")
            receipt.write_text(encoded, encoding="utf-8")
            self.assertIn("Privacy audit", error_message())

    def test_require_complete_rejects_not_measured_fields(self):
        with tempfile.TemporaryDirectory() as directory:
            receipt_path = Path(directory) / "receipt.json"
            markdown_path = Path(directory) / "tiers.md"
            args = ["--check", "--json", str(receipt_path), "--md", str(markdown_path), "--require-complete"]

            complete = copy.deepcopy(self.receipt)
            for tier in self.tiers:
                if tier.short_id in scenario.NATIVE_SIZE_TIERS and complete["tiers"][tier.name]["artifact"] == scenario.NOT_MEASURED:
                    complete["tiers"][tier.name]["artifact"] = {"stripped_bytes": 12345}
            receipt_path.write_text(json.dumps(complete), encoding="utf-8")
            markdown_path.write_bytes(scenario.render_markdown(complete).encode("utf-8"))
            with contextlib.redirect_stdout(io.StringIO()):
                self.assertEqual(scenario.main(args), 0)

            missing_wasm = copy.deepcopy(complete)
            missing_wasm["wasm_tools"] = scenario.NOT_MEASURED
            for tier in self.tiers:
                if tier.web_profile:
                    missing_wasm["tiers"][tier.name]["artifact"] = scenario.NOT_MEASURED
                    missing_wasm["tiers"][tier.name]["latency"] = scenario.NOT_MEASURED
            receipt_path.write_text(json.dumps(missing_wasm), encoding="utf-8")
            markdown_path.write_bytes(scenario.render_markdown(missing_wasm).encode("utf-8"))
            logs = io.StringIO()
            with contextlib.redirect_stderr(logs):
                self.assertEqual(scenario.main(args), 1)
            self.assertIn("Complete receipt requires measured WASM", logs.getvalue())

            missing_native = copy.deepcopy(self.receipt)
            missing_native["tiers"]["T0-analysis"]["artifact"] = scenario.NOT_MEASURED
            receipt_path.write_text(json.dumps(missing_native), encoding="utf-8")
            markdown_path.write_bytes(scenario.render_markdown(missing_native).encode("utf-8"))
            logs = io.StringIO()
            with contextlib.redirect_stderr(logs):
                self.assertEqual(scenario.main(args), 1)
            self.assertIn("Complete receipt requires measured native footprint", logs.getvalue())


if __name__ == "__main__":
    unittest.main()
