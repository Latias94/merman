"""Exercise Python wheel and SDK behavior without loading a native library."""

import importlib.util
import json
from pathlib import Path
import sys
import types
import unittest
from typing import Literal, get_args, get_type_hints
from unittest.mock import Mock, patch


spec = importlib.util.spec_from_file_location(
    "wheel_smoke", Path(__file__).resolve().parents[1] / "examples/wheel_smoke.py"
)
smoke = importlib.util.module_from_spec(spec)
with patch.dict(sys.modules, {"merman": types.ModuleType("merman")}):
    spec.loader.exec_module(smoke)


class WheelSmokeGeometryTests(unittest.TestCase):
    def test_package_version_matches_pep440_release_identity(self):
        for native, installed in (
            ("0.9.3", "0.9.3"),
            ("0.9.3-alpha.5", "0.9.3a5"),
            ("0.9.3-beta.2", "0.9.3b2"),
            ("0.9.3-rc.1+Build-ABC", "0.9.3rc1+build.abc"),
        ):
            with self.subTest(native=native):
                self.assertEqual(smoke.python_package_version(native), installed)

    def test_formula_requires_real_geometry(self):
        svg = (
            '<svg xmlns="http://www.w3.org/2000/svg"><foreignObject><div>'
            '<svg viewBox="0 0 12 8"><path d="M0 0L1 1"/></svg>'
            '</div></foreignObject></svg>'
        )
        self.assertEqual(smoke.assert_math_svg(svg), 1)
        for invalid in (
            svg.replace('viewBox="0 0 12 8"', 'viewBox="0 0 0 8"'),
            svg.replace('viewBox="0 0 12 8"', 'viewBox="0 0 nan 8"'),
            svg.replace('<path d="M0 0L1 1"/>', '<text>x^2</text>'),
            svg.replace('</foreignObject>', '<span>$$x^2$$</span></foreignObject>'),
            '<svg xmlns="http://www.w3.org/2000/svg"><path d="M0 0L1 1"/></svg>',
        ):
            with self.subTest(invalid=invalid), self.assertRaises(RuntimeError):
                smoke.assert_math_svg(invalid)


class EngineShimTests(unittest.TestCase):
    shipped_shim = Path(__file__).resolve().parents[1] / "src/merman/__init__.py"

    @classmethod
    def setUpClass(cls):
        class GeneratedClient:
            def __init__(self):
                self.execute = Mock()

        class GeneratedEngine(GeneratedClient):
            def __init__(self):
                super().__init__()
                self.close = Mock()

        class BindingError(Exception):
            pass

        shim_spec = importlib.util.spec_from_file_location(
            "_merman_sdk_test", cls.shipped_shim,
            submodule_search_locations=[str(cls.shipped_shim.parent)],
        )
        cls.sdk = importlib.util.module_from_spec(shim_spec)
        cls.bindings = Mock(
            Merman=GeneratedClient,
            MermanEngine=GeneratedEngine,
            MermanError=types.SimpleNamespace(Binding=BindingError),
            MermanOperationRequestV4=types.SimpleNamespace,
        )
        modules = {
            f"{shim_spec.name}.{name}": Mock()
            for name in (
                "_text_measurement_protocol",
                "_runtime_catalog",
                "_resource_options",
            )
        }
        modules[shim_spec.name] = cls.sdk
        modules[f"{shim_spec.name}._resource_options"].BINDING_OPTIONS_SCHEMA_VERSION = 4
        modules[f"{shim_spec.name}.merman_uniffi"] = cls.bindings
        with patch.dict(sys.modules, modules):
            shim_spec.loader.exec_module(cls.sdk)
            cls.theme = importlib.import_module(f"{shim_spec.name}.theme")

    def test_shipped_engine_shim_matches_generator_template(self):
        template = (
            Path(__file__).resolve().parents[4]
            / "crates/merman-uniffi/python/package_init.py"
        )
        self.assertEqual(self.shipped_shim.read_bytes(), template.read_bytes())

    def test_svg_options_mixed_family_and_compatibility(self):
        options = self.sdk.svg_options_json
        self.assertEqual(json.loads(options(profile="auto")), {"version": 4, "svg": {"profile": "auto"}})
        base = '{"layout":{"prefer_shoal":true,"backend":"dagre"},"compatibility":"mermaid-13"}'
        self.assertEqual(json.loads(options(base_options_json=base)), {**json.loads(base), "version": 4})
        for prefer in (False, True):
            request = options(base_options_json=base, prefer_shoal=prefer, compatibility="mermaid-12")
            self.assertEqual(json.loads(request), {
                "version": 4, "compatibility": "mermaid-12",
                "layout": {"backend": "dagre", "prefer_shoal": prefer},
            })
        for invalid in ({"prefer_shoal": 1}, {"compatibility": "latest"},
                        {"prefer_shoal": True, "base_options_json": '{"layout":1}'}):
            with self.assertRaises(ValueError):
                options(**invalid)

    def test_svg_options_exports_all_profiles_and_layout_backends(self):
        self.assertIn("svg_options_json", self.sdk.__all__)
        options = self.sdk.svg_options_json
        self.assertEqual(json.loads(options()), {"version": 4})
        for profile in ("parity", "compact", "auto"):
            with self.subTest(profile=profile):
                self.assertEqual(
                    json.loads(options(profile=profile)), {"version": 4, "svg": {"profile": profile}}
                )
        for backend in ("dagre", "elk", "cose-bilkent", "cytoscape", "shoal", "grid", "layered"):
            with self.subTest(backend=backend):
                self.assertEqual(
                    json.loads(options(layout_backend=backend)),
                    {"version": 4, "layout": {"backend": backend}},
                )

    def test_svg_options_overlays_base_without_losing_sibling_values(self):
        base = json.dumps({
            "svg": {"profile": "parity", "diagram_id": "preview"},
            "layout": {"backend": "dagre"},
            "site_config": {"theme": "neutral"},
            "resources": {"profile": "constrained"},
        })
        self.assertEqual(
            json.loads(self.sdk.svg_options_json(profile="auto", layout_backend="shoal", base_options_json=base)),
            {
                "version": 4,
                "svg": {"profile": "auto", "diagram_id": "preview"},
                "layout": {"backend": "shoal"},
                "site_config": {"theme": "neutral"},
                "resources": {"profile": "constrained"},
            },
        )
        self.assertEqual(
            json.loads(self.sdk.svg_options_json(base_options_json=base)),
            {"version": 4, **json.loads(base)},
        )

    def test_svg_options_rejects_invalid_base_and_setting_values(self):
        options = self.sdk.svg_options_json
        for base in ("[]", '{"version":3}', '{"version":4.0}', '{"svg":[]}', "invalid"):
            with self.subTest(base=base), self.assertRaises(ValueError):
                options(profile="auto", base_options_json=base)
        with self.assertRaises(ValueError):
            options(profile="unknown")
        with self.assertRaises(ValueError):
            options(layout_backend="unknown")

    def test_svg_options_typed_compatibility_draw_list_theme_background_and_fit_width(self):
        self.assertIn("MermanCompatibility", self.sdk.__all__)
        compat = self.sdk.MermanCompatibility
        options = self.sdk.svg_options_json
        base = json.dumps({
            "svg": {"diagram_id": "preview"},
            "layout": {"container_width": 640},
            "site_config": {"theme": "neutral"},
        })
        merged = json.loads(options(
            profile="compact",
            layout_backend="shoal",
            prefer_shoal=True,
            compatibility=compat.MERMAID_12,
            base_options_json=base,
            draw_list_expand_markers=True,
            theme="studio",
            background="transparent",
            fit_width=True,
        ))
        self.assertEqual(merged, {
            "version": 4,
            "compatibility": "mermaid-12",
            "theme": "studio",
            "background": "transparent",
            "svg": {"diagram_id": "preview", "profile": "compact"},
            "layout": {
                "container_width": 640,
                "backend": "shoal",
                "prefer_shoal": True,
                "adaptation": "fit-width",
            },
            "draw_list": {"expand_markers": True},
            "site_config": {"theme": "neutral"},
        })
        self.assertEqual(
            json.loads(options(
                compatibility=compat.MERMAID_13,
                theme={"preset": "studio", "appearance": "dark"},
                fit_width=False,
                draw_list_expand_markers=False,
            )),
            {
                "version": 4,
                "compatibility": "mermaid-13",
                "theme": {"preset": "studio", "appearance": "dark"},
                "layout": {"adaptation": "none"},
                "draw_list": {"expand_markers": False},
            },
        )
        for invalid in (
            {"draw_list_expand_markers": "true"},
            {"fit_width": 1},
            {"theme": 123},
            {"background": 123},
            {"draw_list_expand_markers": True, "base_options_json": '{"draw_list":1}'},
        ):
            with self.subTest(invalid=invalid), self.assertRaises(ValueError):
                options(**invalid)

    def test_theme_notice_types_include_appearance_polarity_with_optional_family(self):
        namespace = vars(self.theme)
        with patch.dict(sys.modules, {self.theme.__name__: self.theme}):
            (notice,) = [
                variant
                for variant in get_args(self.theme.ThemeNotice)
                if get_type_hints(variant, namespace, namespace)["kind"]
                == Literal["appearance_polarity_mismatch"]
            ]
            self.assertEqual(
                get_type_hints(notice, namespace, namespace)["appearance"],
                Literal["light", "dark"],
            )
        self.assertEqual(notice.__required_keys__, {"kind", "appearance"})
        self.assertEqual(notice.__optional_keys__, {"family"})

    def test_context_manager_returns_generated_engine_and_closes_on_exit(self):
        self.assertIs(self.sdk.MermanEngine, self.bindings.MermanEngine)
        engine = self.sdk.MermanEngine()

        with engine as active:
            self.assertIs(active, engine)
            engine.close.assert_not_called()

        engine.close.assert_called_once_with()

    def test_context_manager_closes_and_propagates_body_error(self):
        engine = self.sdk.MermanEngine()
        error = ValueError("body failed")

        with self.assertRaises(ValueError) as caught, engine:
            raise error

        self.assertIs(caught.exception, error)
        engine.close.assert_called_once_with()

    def test_context_manager_propagates_close_error_with_body_as_context(self):
        engine = self.sdk.MermanEngine()
        error_type = self.sdk.MermanError.Binding
        close_error = error_type("engine is busy")
        body_error = ValueError("body failed")
        engine.close.side_effect = close_error

        with self.assertRaises(error_type) as caught, engine:
            raise body_error

        self.assertIs(caught.exception, close_error)
        self.assertIs(caught.exception.__context__, body_error)
        engine.close.assert_called_once_with()

    def test_export_theme_preset_sends_raw_id_and_returns_editable_document(self):
        document = {
            "schema_version": 2, "id": "studio", "appearances": {"light": {}, "dark": {}}
        }
        for client in (self.sdk.Merman(), self.sdk.MermanEngine()):
            with self.subTest(client=type(client).__name__):
                client.execute.return_value = types.SimpleNamespace(data=json.dumps(document).encode())
                self.assertEqual(self.theme.export_theme_preset(client, "studio"), document)
                client.execute.assert_called_once_with(types.SimpleNamespace(
                    operation_id="export-theme-preset", source="studio",
                    uri=None, options_json=None, control=None,
                ))

    def test_resolve_theme_sends_inline_mapping_without_default_options(self):
        engine = self.sdk.MermanEngine()
        document = types.MappingProxyType({"schema_version": 2, "extends": "studio"})
        response = {"ok": True, "resolved": {"appearance": "light"}, "notices": []}
        engine.execute.return_value = types.SimpleNamespace(data=json.dumps(response).encode())
        self.assertEqual(self.theme.resolve_theme(engine, document), response)
        engine.execute.assert_called_once_with(types.SimpleNamespace(
            operation_id="resolve-theme", source='{"document":{"schema_version":2,"extends":"studio"}}',
            uri=None, options_json=None, control=None,
        ))

    def test_resolve_theme_preserves_raw_text_diagnostics_and_explicit_options(self):
        client = self.sdk.Merman()
        raw = '  {\r\n  "name": "Café 🐈",\r\n  "schema_version": 2,\r\n  "schema_version": 2\r\n}\r\n'
        diagnostic = {
            "ok": False, "line": 4, "column": 18, "path": ".", "message": "duplicate key"
        }
        client.execute.return_value = types.SimpleNamespace(data=json.dumps(diagnostic).encode())
        result = self.theme.resolve_theme(client, raw, appearance="dark", auto_fix_contrast=False)
        self.assertEqual(result, diagnostic)
        client.execute.assert_called_once()
        request = client.execute.call_args.args[0]
        self.assertEqual(request.operation_id, "resolve-theme")
        self.assertEqual(request.uri, None)
        self.assertEqual(request.options_json, None)
        self.assertEqual(request.control, None)
        self.assertEqual(json.loads(request.source), {
            "document": raw, "appearance": "dark", "auto_fix_contrast": False,
        })

    def test_resolve_theme_propagates_binding_errors_unchanged(self):
        engine = self.sdk.MermanEngine()
        error_type = self.sdk.MermanError.Binding
        error = error_type("missing capability")
        engine.execute.side_effect = error

        with self.assertRaises(error_type) as caught:
            self.theme.resolve_theme(engine, {"schema_version": 2}, auto_fix_contrast=True)

        self.assertIs(caught.exception, error)
        engine.execute.assert_called_once()
        self.assertEqual(json.loads(engine.execute.call_args.args[0].source), {
            "document": {"schema_version": 2}, "auto_fix_contrast": True,
        })

    def test_resolve_theme_normalizes_nested_mappings_rejects_nan_and_forwards_control(self):
        engine = self.sdk.MermanEngine()
        control = types.SimpleNamespace(timeout_ms=250)
        nested = types.MappingProxyType({
            "schema_version": 2,
            "extends": "studio",
            "seed": types.MappingProxyType({"canvas": "#ffffff"}),
            "overrides": (types.MappingProxyType({"family": "flowchart"}),),
        })
        response = {"ok": True, "resolved": {"appearance": "light"}, "notices": []}
        engine.execute.return_value = types.SimpleNamespace(data=json.dumps(response).encode())

        self.assertEqual(self.theme.resolve_theme(engine, nested, control=control), response)
        request = engine.execute.call_args.args[0]
        self.assertIs(request.control, control)
        self.assertEqual(json.loads(request.source), {
            "document": {
                "schema_version": 2,
                "extends": "studio",
                "seed": {"canvas": "#ffffff"},
                "overrides": [{"family": "flowchart"}],
            }
        })

        with self.assertRaises(ValueError):
            self.theme.resolve_theme(engine, {"schema_version": 2, "form": {"radius": float("nan")}})
        with self.assertRaises(ValueError):
            self.theme.resolve_theme(engine, {"schema_version": 2, "form": {"radius": float("inf")}})

        engine.execute.reset_mock()
        preset_doc = {"schema_version": 2, "id": "studio", "appearances": {"light": {}, "dark": {}}}
        engine.execute.return_value = types.SimpleNamespace(data=json.dumps(preset_doc).encode())
        self.assertEqual(self.theme.export_theme_preset(engine, "studio", control=control), preset_doc)
        self.assertIs(engine.execute.call_args.args[0].control, control)

    def test_pyproject_packages_pep561_typing_markers(self):
        pyproject = (Path(__file__).resolve().parents[1] / "pyproject.toml").read_text(encoding="utf-8")
        self.assertIn('"py.typed"', pyproject)
        self.assertIn('"merman.theme" = ["*.pyi", "py.typed"]', pyproject)
        self.assertTrue((Path(__file__).resolve().parents[1] / "src/merman/py.typed").is_file())
        self.assertTrue((Path(__file__).resolve().parents[1] / "src/merman/theme/py.typed").is_file())


class GeneratedBindingsTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        if importlib.util.find_spec("merman") is None:
            raise unittest.SkipTest("generate the native Python bindings or install the wheel")
        import merman
        from merman import theme

        cls.sdk = merman
        cls.theme = theme

    def test_svg_result_defaults_metadata_and_closed_error(self):
        source = "flowchart LR\nA --> B"
        with self.sdk.MermanEngine(None, None) as engine:
            for client in (self.sdk.Merman(), engine):
                result = client.render_svg_result(source)
                self.assertIn(b"<svg", result.data)
                self.assertEqual(result.metadata.operation_id, "svg")
                self.assertEqual(result.metadata.byte_length, len(result.data))
        with self.assertRaises(self.sdk.MermanError.Binding) as caught:
            engine.render_svg_result(source)
        self.assertEqual(caught.exception.code_name, "MERMAN_INVALID_ARGUMENT")

    def test_theme_compile_reports_and_round_trips_authored_documents(self):
        document = {
            "schema_version": 2,
            "extends": "studio",
            "roles": {"text.primary": "#EEEEEE"},
        }
        with self.sdk.MermanEngine(None, None) as engine:
            for client in (self.sdk.Merman(), engine):
                expanded = self.theme.resolve_theme(client, document, appearance="light", expand=True)
                self.assertIs(expanded["ok"], True)
                self.assertEqual(expanded["contrast_grade"], "warning")
                rows = expanded["contrast_rows"]
                self.assertEqual(len(rows), 13)
                self.assertTrue(all({"foreground", "background", "ratio"} <= set(row) for row in rows))
                self.assertNotIn("extends", expanded["expanded_document"])
                self.assertNotIn("fixed_document", expanded)
                fixed = self.theme.resolve_theme(
                    client, document, appearance="light", auto_fix_contrast=True,
                )
                self.assertIs(fixed["ok"], True)
                self.assertNotEqual(fixed["contrast_grade"], "warning")
                self.assertEqual(fixed["fixed_document"]["schema_version"], 2)
                self.assertNotIn("expanded_document", fixed)


if __name__ == "__main__":
    unittest.main()
