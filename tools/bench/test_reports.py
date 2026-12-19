import argparse
from contextlib import redirect_stderr, redirect_stdout
from copy import deepcopy
from hashlib import sha256
import io
import json
from pathlib import Path
from statistics import median
import tempfile
import unittest
from unittest.mock import patch

from bench import main as bench_main
from merman_bench.workloads import STAGE_PHASES, main, write
from merman_bench.report import FORMAT, add_report_parser, code_span, generate_report, render
from merman_bench.report_surfaces import load_stages
from merman_bench.report_node import _variant_engines
from merman_bench.reference import _product, same_svg_contract
from test_nodes import node_report


REPORTS = Path(__file__).resolve().parents[2] / "docs/performance/reports"


class ConstructorOptionsTests(unittest.TestCase):
    def test_raw_and_frozen_engine_options_require_the_same_json_object(self):
        with tempfile.TemporaryDirectory() as temp:
            directory = Path(temp)
            rounds = dict(variants="variants.json", left="a", process_rounds=2, warm_batches_per_worker=1)
            for engine, bad in [("pele", "{}"), *(("merman", value) for value in
                                  (None, {}, 42, "", "   ", "false", "null", "[]", "{", '{"x":Infinity}'))]:
                variant = dict(label="a", options_json=None, engine_options_json=bad)
                raw = node_report("node", engine)
                raw["variant"] = variant
                recipe = dict(plan_sha256="test", left="a", process_rounds=2, samples=1,
                              variants=[dict(variant, engine=engine), dict(label="b", engine="merman", options_json=None)])
                (directory / "variants.json").write_text(json.dumps(recipe), encoding="utf-8")
                with self.subTest(engine=engine, value=bad), self.assertRaises(ValueError):
                    _variant_engines(directory, rounds, "test")
                with self.assertRaises(ValueError):
                    _product(raw, True)

    def test_matching_contract_never_guesses_a_constructor_merge(self):
        base = dict(package="merman", version="1", backend="napi")
        text = '{"layout":{"prefer_shoal":true}}'
        constructor = dict(base, variant=dict(options_json="{}", engine_options_json=text))
        self.assertFalse(same_svg_contract(constructor, dict(base, variant=dict(options_json=text))))
        self.assertFalse(same_svg_contract(constructor, dict(base, variant=dict(
            options_json="{}", engine_options_json=text.replace("true", "1")))))
        self.assertTrue(same_svg_contract(constructor, deepcopy(constructor)))


def example_receipt():
    return json.loads((REPORTS / "2026-11-23-windows-x64.json").read_bytes())


def page_for(**lanes):
    return render(dict(format=FORMAT, date="2026-11-23", measurements=lanes), "reader.json").decode()


def timing_row(name, times, planned=8, **fields):
    pairs = [dict(round=i, merman_ms=merman, peer_ms=peer, ratio=peer / merman)
             for i, (merman, peer) in enumerate(times, 1)]
    ratios = [p["ratio"] for p in pairs]
    complete = len(pairs) == planned
    return dict(scenario=name, peer="pele", requests_per_batch=3, planned_pairs=planned, eligible_pairs=len(pairs),
                status="complete" if complete else "partial" if pairs else "unavailable", pairs=pairs,
                merman_ms=median(p["merman_ms"] for p in pairs) if complete else None,
                peer_ms=median(p["peer_ms"] for p in pairs) if complete else None,
                ratio=dict(min=min(ratios), median=median(ratios), max=max(ratios)) if complete else None, **fields)


def stage_samples():
    clock = {phase: dict(elapsed_ns=0, calls=0) for phase in STAGE_PHASES}
    clock["end_to_end"] = dict(elapsed_ns=2, calls=1)
    counters = dict(allocations=0, allocated_bytes=0, peak_growth_bytes=0)
    memory = {phase: counters for phase in STAGE_PHASES | {"unattributed", "end_to_end"}}
    return dict(elapsed_ns=2, unattributed_ns=2, stages=clock), dict(counters, stages=memory)


import sys
from merman_bench import comment as render_perf_comment


class ReaderReportsTest(unittest.TestCase):
    def test_stage_revision_code_span_preserves_underscores(self):
        page = page_for(rust_stages=dict(revision="probe_revision", rows=[]))
        self.assertIn("The recorded build revision is `probe_revision`.", page)

    def test_code_span_omits_empty_and_whitespace_only_values(self):
        self.assertEqual(code_span(""), "")
        self.assertEqual(code_span(" \t\n "), "")

    def test_published_markdown_replays_from_the_portable_receipt_alone(self):
        receipts = sorted(REPORTS.glob("*.json"))
        self.assertTrue(receipts)
        for receipt in receipts:
            with self.subTest(receipt=receipt.name), redirect_stdout(io.StringIO()):
                self.assertEqual(main(["report", "--from", str(receipt), "--check"]), 0)
                page = receipt.with_suffix(".md").read_bytes()
                self.assertLess(page.index(b"## Overview"), page.index(b"## Reproduce this report"))
                self.assertIn(receipt.with_suffix(".md").name, (REPORTS / "README.md").read_text(encoding="utf-8"))
                self.assertIn(receipt.name.encode(), page)
                raw = receipt.read_bytes()
                for local in (b"E:\\\\Rust", b"C:\\\\Users", b"/Users/", b"/home/runner/", b"DESKTOP-", b'"hostname"', b"<svg", b"/node_modules/"):
                    self.assertNotIn(local, raw)

    def test_check_detects_an_edit_and_regeneration_restores_only_markdown(self):
        with tempfile.TemporaryDirectory() as tmp, redirect_stdout(io.StringIO()), redirect_stderr(io.StringIO()):
            copy = Path(tmp) / "copied measurements.json"
            copy.write_bytes(next(REPORTS.glob("*.json")).read_bytes())
            original = copy.read_bytes()
            self.assertEqual(main(["report", "--from", str(copy)]), 0)
            generated = copy.with_suffix(".md").read_bytes()
            self.assertIn(b"(copied%20measurements.json)", generated)
            copy.with_suffix(".md").write_bytes(generated.replace(b"\n", b"\r\n"))
            self.assertEqual(main(["report", "--from", str(copy), "--check"]), 0)
            copy.with_suffix(".md").write_bytes(b"Edited")
            with self.assertRaises(SystemExit):
                main(["report", "--from", str(copy), "--check"])
            self.assertEqual(copy.with_suffix(".md").read_bytes(), b"Edited")
            self.assertEqual(main(["report", "--from", str(copy)]), 0)
            self.assertEqual(copy.with_suffix(".md").read_bytes(), generated)
            self.assertEqual(copy.read_bytes(), original)

    def test_regeneration_can_update_existing_report_when_atomic_replace_is_denied(self):
        with tempfile.TemporaryDirectory() as tmp, redirect_stdout(io.StringIO()):
            receipt = Path(tmp) / "measurement.json"
            receipt.write_bytes(next(REPORTS.glob("*.json")).read_bytes())
            original = receipt.with_suffix(".md")
            original.write_bytes(b"old generated report")
            with patch("merman_bench.report.os.replace", side_effect=PermissionError("reader holds a file handle")):
                self.assertEqual(main(["report", "--from", str(receipt)]), 0)
            self.assertIn(b"(measurement.json)", original.read_bytes())
            self.assertEqual(main(["report", "--from", str(receipt), "--check"]), 0)

    def test_without_independent_samples_coverage_publishes_no_timing(self):
        source = example_receipt()
        only = {"node_coverage": source["measurements"]["node_coverage"]}
        draft = render({**source, "measurements": only, "note": "local <preview> [abc](ref)", "raw_url": None}, "reader.json")
        self.assertIn(b"No independent Node timing rounds", draft)
        self.assertIn(b"No browser corpus was included", draft)
        self.assertIn(b"&lt;preview&gt;", draft)
        self.assertNotIn(b"[abc](ref)", draft)
        self.assertNotIn(b"Peer / Merman (range)", draft)
        self.assertIn(b"| Both completed | Both repeatable |", draft)
        self.assertIn(b"no Node startup or peak RSS measurements", draft)
        with self.assertRaisesRegex(ValueError, "HTTPS"):
            render({**source, "raw_url": "https://user:password@example.org/archive"}, "reader.json")

    def test_node_uses_paired_ratios_and_explains_split_and_tied_rounds(self):
        rounds = example_receipt()["measurements"]["node_rounds"]
        checked = dict(planned=2, passed_pairs=8)
        rounds["latency"] = [
            timing_row("split", [(1, 8), (4, 2)] * 4, distinct_sources=1, visual_checks=checked),
            timing_row("one-tie", [(1, 2)] * 7 + [(1, 1)], visual_checks=checked),
            timing_row("all-tied", [(1, 1)] * 8, visual_checks=checked),
        ]
        page = page_for(node_rounds=rounds)
        self.assertIn("| split | Pele | 3 / 1 | 2.500 | 5.000 | 4.250 (0.500–8.000) | "
                      "Uncertain. Pele faster in 4/8 rounds, Merman in 4/8.", page)
        self.assertIn("Uncertain. Pele faster in 0/8 rounds, Merman in 7/8, 1 tied.", page)
        self.assertIn("No direction. All 8 pairs tied.", page)
        self.assertIn("0 consistent with verified drawing properties", page)
        self.assertIn("3 with mixed or tied rounds", page)

    def test_node_requires_complete_pairs_and_passing_drawing_checks_for_a_qualified_direction(self):
        source = example_receipt()
        rounds = source["measurements"]["node_rounds"]
        passed = dict(planned=2, passed_pairs=8)
        rounds["latency"] = [
            timing_row("audited-peer", [(2, 1)] * 8, visual_checks=passed),
            timing_row("audited-merman", [(1, 2)] * 8, visual_checks=passed),
            timing_row("labels", [(2, 1)] * 8, visual_checks=dict(planned=0, passed_pairs=0)),
            timing_row("legacy", [(2, 1)] * 8),
            timing_row("incomplete-audit", [(2, 1)] * 8, visual_checks=dict(planned=2, passed_pairs=7)),
            timing_row("partial", [(2, 1)] * 7, visual_checks=passed, reasons=["missing-evidence"]),
            timing_row("missing", [], reasons=["missing-product"]),
        ]
        rounds.pop("startup", None)
        note = "A separate visual spot check covered six SVGs."
        page = render({**source, "note": note, "measurements": {"node_coverage": source["measurements"]["node_coverage"],
                                                               "node_rounds": rounds}}, "reader.json").decode()
        self.assertIn(note, page)
        for faster in ("Pele", "Merman"):
            self.assertIn(f"{faster} faster in 8/8 rounds with the declared drawing properties verified. "
                          "| Checks declared for 2/3 requests. Both passed all declared properties in 8/8 pairs.", page)
        self.assertIn("| incomplete-audit | Pele | 3 / — | — | — | — | Warm ratio withheld. "
                      "Required drawing evidence failed or is incomplete. | Checks declared for 2/3 requests. "
                      "Both passed all declared properties in 7/8 pairs.", page)
        for evidence in ("SVG and any declared labels only", "Drawing checks unreported for this row"):
            self.assertIn(f"Timing only. Pele faster in 8/8 rounds. | {evidence}", page)
        self.assertIn("| legacy | Pele | 3 / — |", page)
        self.assertIn("| partial | Pele | 3 / — | — | — | — | Insufficient data. 7/8 eligible pairs (missing-evidence).", page)
        self.assertIn("Insufficient data. 0/8 eligible pairs (missing-product).", page)
        self.assertIn("2 consistent with verified drawing properties, 2 consistent on timing alone, 3 with insufficient data", page)
        self.assertIn("no Node startup or peak RSS measurements", page)

    def test_node_startup_keeps_the_first_svg_when_a_later_request_is_an_expected_rejection(self):
        rounds = example_receipt()["measurements"]["node_rounds"]
        rounds["planned"]["scenarios"] = 1
        rounds["latency"] = [timing_row("editor-fixed-id", [], distinct_sources=3, reasons=["expected-rejection"],
                                       visual_checks=dict(planned=0, passed_pairs=0))]
        worker = dict(scenario="editor-fixed-id", engine="merman", workers=8, planned_workers=8, initialize_ms=6,
                      first_svg_ms=1.5, init_through_first_svg_ms=9.75, peak_rss_mib=120.25)
        rounds["startup"] = [worker, dict(worker, engine="pele", init_through_first_svg_ms=None, peak_rss_mib=None),
                             dict(worker, engine="mermaid-v13", workers=0, initialize_ms=None, first_svg_ms=None,
                                  init_through_first_svg_ms=None, peak_rss_mib=None)]
        page = page_for(node_rounds=rounds)
        self.assertIn("| editor-fixed-id | Pele | 3 / 3 | — | — | — | Warm ratio withheld. "
                      "The batch includes an expected rejection (0/8 eligible pairs).", page)
        self.assertIn("1 scenario/peer comparison in the 1-scenario plan", page)
        self.assertIn("1 withheld for expected rejections", page)
        self.assertIn("| editor-fixed-id | Merman | 8/8 | 6.000 | 1.500 | 9.750 | 120.250 |", page)
        self.assertIn("| editor-fixed-id | Pele | 8/8 | 6.000 | 1.500 | — | — |", page)
        self.assertIn("| editor-fixed-id | Mermaid v13 | 0/8 | — | — | — | — |", page)
        self.assertIn("including warm batches and output validation", page)

    def test_node_startup_describes_the_recorded_peak_rss_boundary(self):
        rounds = example_receipt()["measurements"]["node_rounds"]
        legacy = page_for(node_rounds=rounds)
        rounds["peak_rss_boundary"] = "after-validation"
        self.assertEqual(page_for(node_rounds=rounds), legacy)

        rounds["peak_rss_boundary"] = "after-final-render-before-validation"
        page = page_for(node_rounds=rounds)
        self.assertIn("after the final warm batch and before output validation and drawing capture", page)
        self.assertIn("including retained SVG strings", page)
        self.assertNotIn("including warm batches and output validation", page)

    def test_browser_prints_only_recorded_intervals_and_owner_ratios(self):
        browser = example_receipt()["measurements"]["browser"]
        for row in browser["rows"]:
            row["warm"].pop("budgeted_svg_ms", None)
        self.assertIn("no warm SVG byte-budget timings", page_for(browser=browser))
        first, second = browser["rows"][:2]
        first["warm"]["budgeted_svg_ms"] = dict(left=2, right=6, right_over_left=3)
        first["warm"].update(median_ms=dict(left=16, right=24, right_over_left=None), ratio_withheld_reason="Withheld")
        page = page_for(browser=browser)
        self.assertIn(f"| {first['id']} | warm | 16.000 | 24.000 | — |", page)
        self.assertIn(f"| {first['id']} | 2.000 | 6.000 | 3.000 |", page)
        self.assertIn(f"| {second['id']} | — | — | — |", page)
        self.assertIn("requestAnimationFrame", page)
        self.assertIn("DOM layout", page)
        first["warm"]["budgeted_svg_ms"].update(right=None, right_over_left=None)
        self.assertIn(f"| {first['id']} | 2.000 | — | — |", page_for(browser=browser))

    def test_cli_coverage_counts_distinct_sources_and_names_the_settings(self):
        export = next(lane for lane in example_receipt()["measurements"]["cli"] if lane["format"] == "svg")
        row = export["rows"][0]
        request = row["requests"][0]
        missing = dict(request, source_sha256="b" * 64, right=dict(state="missing", statuses=["timeout"]))
        row.update(id="repeat", requests=[request, request, missing], planned_requests=3, common_stable=2,
                   stable_coverage=dict(requests=2, distinct_sources=1), complete_batch_ms=None,
                   complete_batch_withheld_reason="Incomplete batch")
        export["rows"] = [row]
        export["coverage"].update(planned_requests=26, reported_requests=3, common_stable=2, planned_distinct_sources=25,
                                  planned_scenarios=5, reported_scenarios=1)
        page = page_for(cli=[export])
        self.assertIn("| repeat | 2/3 | 1/2 | renderer defaults | — | — | — |", page)
        self.assertIn("Incomplete batch", page)
        self.assertIn("SVG (25 distinct sources planned,", page)
        self.assertIn("2/26 requests in a 5-scenario plan with 25 distinct sources", page)
        self.assertIn("CLI PNG exports", page)

    def test_cli_note_stays_with_the_results_on_collection_and_replay(self):
        export = example_receipt()["measurements"]["cli"][0]
        note = ("Published builds.\r\n\r\nCLI: The controlled PNG settings are in a separate receipt.\r\n\r\n"
                "Host details accompany the run.\r\n\r\nCLI: Both CLIs process a whole Markdown document in one process\r\n"
                "and write updated Markdown plus one <svg> per diagram.")
        with tempfile.TemporaryDirectory() as tmp, redirect_stdout(io.StringIO()):
            page = Path(tmp) / "report.md"
            with patch("merman_bench.report_surfaces.load_cli", return_value=export):
                self.assertEqual(main(["report", "--cli", "plan", "left", "right", "--date", "2026-11-23",
                                       "--note", note, "--out", str(page)]), 0)
            receipt = page.with_suffix(".json")
            self.assertEqual(json.loads(receipt.read_bytes())["note"], note)
            self.assertEqual(main(["report", "--from", str(receipt), "--check"]), 0)
            markdown = page.read_text(encoding="utf-8")
        overview = markdown.partition("## Node rendering coverage")[0]
        cli = markdown.split("## Command-line exports", 1)[1].partition("## Browser rendering")[0]
        self.assertIn("Published builds.\n\nHost details accompany the run.", overview)
        self.assertNotIn("controlled PNG", overview)
        self.assertTrue(cli.rstrip().endswith("**CLI note.** The controlled PNG settings are in a separate receipt.\n\n"
                        "Both CLIs process a whole Markdown document in one process and write updated Markdown "
                        "plus one &lt;svg&gt; per diagram."))

    def test_rust_identifies_the_local_stress_probe_and_links_downloadable_evidence(self):
        source = example_receipt()
        rust = source["measurements"]["rust_work"]
        revision = rust["products"]["merman"]["revision"]
        raw_url = "https://raw.githubusercontent.com/Latias94/merman/" + "a" * 40 + "/audit.json"
        page = render({**source, "note": None, "measurements": {"rust_work": rust}, "raw_url": raw_url}, "local.json").decode()
        self.assertIn(f"local Rust runner (recorded revision `{revision}`)", page)
        self.assertIn(f"{rust['coverage']['planned_topologies']} planned Flowchart stress controls", page)
        self.assertIn(f"[Download the raw audit data](<{raw_url}>)", page)
        self.assertIn("(local.json)", page)
        rust["products"]["merman"]["revision"] = None
        self.assertIn("local Rust runner (revision unreported)", page_for(rust_work=rust))

    def test_native_stage_layout_displays_realized_backends_when_they_differ(self):
        row = dict(layout="shoal", status="ok", stages=[dict(stage="layout", elapsed_ns=1_500_000)])
        page = page_for(rust_stages=dict(rows=[
            dict(row, scenario="changed", backends=["native"]),
            dict(row, scenario="mixed", backends=["shoal", "native"]),
            dict(row, scenario="matched", backends=["shoal"]),
            dict(row, scenario="historical"),
            dict(row, scenario="unobserved", backends=[], stages=[], status="unavailable"),
        ]))
        for name, layout in (("changed", "shoal → native"), ("mixed", "shoal → shoal, native"),
                             ("matched", "shoal"), ("historical", "shoal")):
            self.assertIn(f"| {name} | {layout} | layout | 1.500 |", page)
        self.assertIn("| unobserved | shoal | unavailable | — |", page)

    def test_native_stage_reader_requires_one_collection_identity(self):
        clock, memory = stage_samples()
        row = dict(samples=[clock], memory_samples=[memory])
        options = dict(metric="stages", operation="svg-data", site_layout="dagre",
                       resource_profile="interactive", samples=1, with_memory=True)
        dagre = dict(options=options, plan_sha256="a" * 64, runner_sha256="b" * 64,
                     memory_runner_sha256="c" * 64, harness_sha256="d" * 64,
                     revision="e" * 40, host=["Windows", "AMD64", "local-host"],
                     rows={"small-svg": row})
        elk = dict(dagre, options=dict(options, site_layout="elk"))
        report = dict(schema_version=1, surface="rust-stages", layouts=dict(dagre=dagre, elk=elk))
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp) / "stages.json"

            def read(payload):
                path.write_text(json.dumps(payload), encoding="utf-8")
                return load_stages(path)

            accepted = read(report)
            self.assertEqual([row["layout"] for row in accepted["rows"]], ["dagre", "elk"])
            self.assertEqual(accepted["revision"], dagre["revision"])
            self.assertNotIn("local-host", json.dumps(accepted))
            clock_only = deepcopy(report)
            for observation in clock_only["layouts"].values():
                del observation["options"]["with_memory"]
                del observation["memory_runner_sha256"]
                observation["revision"] = None
                observation["rows"] = {"small-svg": dict(samples=row["samples"])}
            del clock_only["layouts"]["dagre"]["revision"]
            historical = read(clock_only)
            self.assertNotIn("revision", historical)
            self.assertEqual(historical["runners"], {
                layout: {"runner_sha256": "b" * 64} for layout in ("dagre", "elk")
            })
            for field, value in (
                ("runner_sha256", "f" * 64),
                ("memory_runner_sha256", "f" * 64),
                ("harness_sha256", "f" * 64),
                ("revision", None),
                ("host", ["Darwin", "arm64", "another-host"]),
                ("options", dict(elk["options"], resource_profile="constrained")),
                ("rows", {"fan-in-500": row}),
            ):
                with self.subTest(field=field):
                    different = deepcopy(report)
                    different["layouts"]["elk"][field] = value
                    with self.assertRaisesRegex(ValueError, "one collection identity"):
                        read(different)
            incomplete = deepcopy(report)
            del incomplete["layouts"]["elk"]["memory_runner_sha256"]
            with self.assertRaisesRegex(ValueError, "clock and allocation runner fingerprints"):
                read(incomplete)

    def test_refuses_to_publish_over_an_existing_dated_pair(self):
        with tempfile.TemporaryDirectory() as tmp:
            directory = Path(tmp)
            source = example_receipt()
            data = {**source, "measurements": {"rust_work": source["measurements"]["rust_work"]}}
            parser = argparse.ArgumentParser()
            add_report_parser(parser.add_subparsers())
            args = parser.parse_args(["report", "--rust-work", "plan.json", "work.json", "--date", source["date"],
                                      "--out", str(directory / "report.md")])
            with patch("merman_bench.report.collect", return_value=data):
                generate_report(args)
                with self.assertRaises(FileExistsError):
                    generate_report(args)
            self.assertEqual(json.loads((directory / "report.json").read_bytes())["format"], FORMAT)


class FrozenStageReceiptsTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.folder = Path(temp.name)
        self.plan = self.folder / "plan.json"
        source = "flowchart LR\nA[Plan]"
        request = dict(source=source, diagram_id="one", source_sha256=sha256(source.encode()).hexdigest())
        write(self.plan, dict(schema_version=1, scenarios=[dict(id="small-svg", requests=[request])]))
        self.common = ["stages", "--plan", str(self.plan), "--layouts", "dagre,elk", "--samples", "1"]
        self.revision = "a" * 40
        self.clock = self.folder / "clock.exe"
        self.memory = self.folder / "memory.exe"
        self.fingerprints = {}
        for runner, key in ((self.clock, "runner_sha256"), (self.memory, "memory_runner_sha256")):
            binary = runner.name.encode()
            runner.write_bytes(binary)
            self.fingerprints[key] = sha256(binary).hexdigest()
            git = {"revision": self.revision}
            if runner == self.memory:
                git.update(dirty=False, dirty_disposition="clean", dirty_entries=[])
            write(runner.with_suffix(".json"), dict(git=git, executable={"sha256": self.fingerprints[key]}))
        self.clock_flags = ["--runner", str(self.clock)]
        self.memory_flags = ["--with-memory", "--memory-runner", str(self.memory)]
        self.clock_receipt = ["--runner-receipt", str(self.clock.with_suffix(".json"))]
        self.memory_receipt = ["--memory-runner-receipt", str(self.memory.with_suffix(".json"))]

    def test_frozen_stage_build_identity_survives_collection_and_publication(self):
        clock, memory = stage_samples()
        svg = '<svg id="one"><text>Plan</text></svg>'

        def child(executable, job):
            with_memory = job["metric"] == "stage-memory"
            self.assertEqual(executable, (self.memory if with_memory else self.clock).resolve())
            response = dict(harness_sha256="d" * 64)
            if job.get("verify_only"):
                layout = job["site"]["layout"]
                request = job["requests"][0]
                response.update(outputs=[svg], layout_evidence=[dict(
                    diagram_id=request["diagram_id"], source_sha256=request["source_sha256"],
                    family="flowchart", backend=layout, fixed_backend=None, required_capabilities=[f"layout-{layout}"],
                )])
            else:
                response.update(sizes=[len(svg)], metrics=memory if with_memory else clock)
            return response

        cases = (
            ("verified", self.clock_flags + self.memory_flags + self.clock_receipt + self.memory_receipt, self.revision, True),
            ("clock-only", self.clock_flags + self.clock_receipt, self.revision, False),
            ("legacy", self.clock_flags + self.memory_flags, None, True),
            ("legacy-mixed", self.memory_flags, None, True),
        )
        for name, flags, revision, with_memory in cases:
            with (
                self.subTest(name=name), redirect_stdout(io.StringIO()), redirect_stderr(io.StringIO()),
                patch("merman_bench.workloads.child", side_effect=child),
                patch("merman_bench.stages.build_runner", return_value=self.clock) as build,
            ):
                raw = self.folder / f"{name}-stages.json"
                with patch("merman_bench.workloads.subprocess") as process:
                    self.assertEqual(bench_main([*self.common, *flags, "--out", str(raw)]), 0)
                process.check_output.assert_not_called()
                if name == "legacy-mixed":
                    build.assert_called_once_with("stages", shoal=False)
                else:
                    build.assert_not_called()
                observations = json.loads(raw.read_bytes())["layouts"]
                self.assertEqual({row["revision"] for row in observations.values()}, {revision})
                page = self.folder / f"{name}-public.md"
                self.assertEqual(bench_main(["report", "--rust-stages", str(raw), "--date", "2026-11-23", "--out", str(page)]), 0)
                receipt = page.with_suffix(".json")
                portable = json.loads(receipt.read_bytes())["measurements"]["rust_stages"]
                self.assertEqual(portable.get("revision"), revision)
                self.assertEqual(portable["plan_sha256"], sha256(self.plan.read_bytes()).hexdigest())
                self.assertEqual(portable["report_sha256"], sha256(raw.read_bytes()).hexdigest())
                fingerprints = self.fingerprints if with_memory else {"runner_sha256": self.fingerprints["runner_sha256"]}
                self.assertEqual(portable["runners"], {layout: fingerprints for layout in ("dagre", "elk")})
                summary = "Times and allocations come from independent executables on the same workload."
                if revision:
                    summary += f" The recorded build revision is `{revision}`."
                self.assertIn(f"## Native phase attribution\n\n{summary}\n\n| Scenario |", page.read_text(encoding="utf-8"))
                self.assertEqual(bench_main(["report", "--from", str(receipt), "--check"]), 0)

    def test_frozen_stage_build_mismatches_fail_before_collection(self):
        flags = self.clock_flags + self.memory_flags + self.clock_receipt + self.memory_receipt
        cases = (
            (self.memory, "git", "revision", "f" * 40, "different Git revisions"),
            (self.clock, "git", "dirty", True, "dirty build receipt"),
            (self.clock, "git", "dirty_disposition", "explicitly_allowed", "dirty build receipt"),
            (self.clock, "git", "dirty_disposition", None, "dirty build receipt"),
            (self.memory, "git", "dirty_entries", [" M tracked.rs"], "dirty build receipt"),
            (self.clock, "executable", "sha256", "f" * 64, "digest differs"),
            (self.memory, "executable", "sha256", "f" * 64, "digest differs"),
        )
        for runner, object_name, field, value, message in cases:
            path = runner.with_suffix(".json")
            original = path.read_bytes()
            receipt = json.loads(original)
            receipt[object_name][field] = value
            write(path, receipt)
            with (
                self.subTest(runner=runner.name, field=field), redirect_stderr(io.StringIO()) as stderr,
                patch("merman_bench.stages.run_rust") as run,
                patch("merman_bench.stages.build_runner", side_effect=AssertionError("unexpected build")),
            ):
                raw, trace = self.folder / "stages.json", self.folder / "trace.json"
                with self.assertRaises(SystemExit) as rejected:
                    bench_main([*self.common, *flags, "--out", str(raw), "--chrome-trace", str(trace)])
                self.assertEqual(rejected.exception.code, 1)
                self.assertIn(message, stderr.getvalue())
                run.assert_not_called()
                self.assertFalse(raw.exists())
                self.assertFalse(trace.exists())
            path.write_bytes(original)

    def test_stage_outputs_cannot_alias_receipts_or_each_other(self):
        receipt = self.clock.with_suffix(".json")
        report = self.folder / "stages.json"
        trace = self.folder / "trace.json"
        original = receipt.read_bytes()
        try:
            report.hardlink_to(receipt)
            trace.hardlink_to(report)
        except (OSError, NotImplementedError) as error:
            self.skipTest(f"hard links unavailable: {error}")

        for flags in (
            self.clock_flags + self.clock_receipt,
            self.clock_flags + ["--chrome-trace", str(trace)],
        ):
            with redirect_stderr(io.StringIO()) as stderr, patch("merman_bench.stages.collect") as collect:
                with self.assertRaises(SystemExit) as rejected:
                    bench_main([*self.common, *flags, "--out", str(report)])
                self.assertEqual(rejected.exception.code, 2)
                self.assertIn("paths distinct", stderr.getvalue())
                collect.assert_not_called()
        self.assertEqual(receipt.read_bytes(), original)


class PerfCommentContractsTest(unittest.TestCase):


    @staticmethod
    def _v2_report(outcome: str) -> dict[str, object]:
        exit_codes = {
            "diagnostic_advisory": 0,
            "confirmed_regression": 1,
            "inconclusive": 3,
            "contract_failure": 2,
        }
        return {
            "schema_version": 2,
            "summary": {
                "outcome": outcome,
                "exit_code": exit_codes[outcome],
                "comparable": 1,
            },
            "selection": {
                "suite": "canary",
                "group": "end_to_end",
                "groups": {"base": "end_to_end", "head": "end_to_end"},
            },
            "comparison": {
                "base_label": "base@abc123",
                "head_label": "head@def456",
            },
            "method": {
                "preset": "long",
                "evidence_mode": "diagnostic"
                if outcome == "diagnostic_advisory"
                else "confirmation",
                "relative_threshold_percent": 10.0,
                "absolute_threshold_ns": 50_000.0,
                "confidence_level": 0.95,
                "confidence_contract": {
                    "simultaneous_confidence_level": 0.95,
                    "component_confidence_level": 0.99375,
                    "family_size": 8,
                    "multiplicity_adjustment": "bonferroni",
                },
                "pair_count": 8,
                "required_pairs": 8,
            },
            "recipes": {
                "base": {"logical_operations": 1},
                "head": {"logical_operations": 1},
            },
            "rows": [
                {
                    "benchmark": "end_to_end/flowchart_medium",
                    "base_benchmark": "end_to_end/flowchart_medium",
                    "head_benchmark": "end_to_end/flowchart_medium",
                    "outcome": outcome,
                    "base_ns": 1_000_000.0,
                    "head_ns": 1_120_000.0,
                    "bounds": {
                        "relative_percent": {
                            "estimate": 12.0,
                            "lower": 10.5,
                            "upper": 13.5,
                        },
                        "absolute_ns": {
                            "estimate": 120_000.0,
                            "lower": 105_000.0,
                            "upper": 135_000.0,
                        },
                    },
                }
            ],
        }

    def test_schema_v2_fails_closed_when_report_and_process_exit_disagree(self) -> None:
        report = self._v2_report("confirmed_regression")
        report["summary"]["exit_code"] = 0

        body = render_perf_comment.render_comment(
            report,
            run_url="https://example.test/run",
            artifact_name="perf-regression",
            process_exit_code=1,
        )

        self.assertIn("Status: `contract failure`", body)
        self.assertIn("exit", body.lower())
        self.assertNotIn("Status: `confirmed regression`", body)

    def test_joint_comment_rejects_missing_certificates_and_unknown_protocol(self) -> None:
        for invalid in ("missing-contract", "unknown-protocol", "unknown-admission"):
            with self.subTest(invalid=invalid):
                report = self._v2_report("confirmed_regression")
                report["method"]["confirmation_protocol"] = "joint_non_regression_v1"
                if invalid == "unknown-protocol":
                    report["method"]["confirmation_protocol"] = "joint_non_regression_v2"
                if invalid == "unknown-admission":
                    report["summary"]["candidate_decision"] = "unknown"
                body = render_perf_comment.render_comment(
                    report,
                    run_url="https://example.test/run",
                    artifact_name="perf-regression",
                    process_exit_code=1,
                )
                self.assertIn("Status: `contract failure`", body)
                self.assertNotIn("Status: `confirmed regression`", body)

    def test_comment_cli_accepts_signal_exit_and_still_writes_fallback(self) -> None:
        with tempfile.TemporaryDirectory() as temp_dir:
            root = Path(temp_dir)
            output_path = root / "comment.md"
            result = render_perf_comment.main(
                [
                    "--json",
                    str(root / "missing.json"),
                    "--out",
                    str(output_path),
                    "--run-url",
                    "https://example.test/run",
                    "--process-exit-code",
                    "137",
                ]
            )
            body = output_path.read_text(encoding="utf-8")

        self.assertEqual(result, 2)
        self.assertIn("report unavailable", body)

    def test_unknown_report_schema_is_explicitly_unsupported_and_never_passed(self) -> None:
        body = render_perf_comment.render_comment(
            {
                "schema_version": 999,
                "summary": {
                    "gate_status": "pass",
                    "outcome": "confirmed_non_regression",
                },
            },
            run_url="https://example.test/run",
            artifact_name="perf-regression",
        )

        self.assertIn("unsupported report schema", body.lower())
        self.assertNotIn("Status: `passed", body)
        self.assertNotIn("Status: `confirmed non-regression`", body)
