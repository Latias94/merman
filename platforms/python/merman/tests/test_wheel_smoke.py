"""Exercise Python wheel and SDK behavior without loading a native library."""

import importlib.util
from pathlib import Path
import sys
import types
import unittest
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
        class GeneratedEngine:
            def __init__(self):
                self.close = Mock()
                self.execute = Mock()

        class BindingError(Exception):
            pass

        shim_spec = importlib.util.spec_from_file_location(
            "_merman_sdk_test", cls.shipped_shim, submodule_search_locations=[]
        )
        cls.sdk = importlib.util.module_from_spec(shim_spec)
        cls.bindings = Mock(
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
        modules[f"{shim_spec.name}.merman_uniffi"] = cls.bindings
        with patch.dict(sys.modules, modules):
            shim_spec.loader.exec_module(cls.sdk)

    def test_shipped_engine_shim_matches_generator_template(self):
        template = (
            Path(__file__).resolve().parents[4]
            / "crates/merman-uniffi/python/package_init.py"
        )
        self.assertEqual(self.shipped_shim.read_bytes(), template.read_bytes())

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

    def test_render_svg_result_returns_the_single_execute_result(self):
        engine = self.sdk.MermanEngine()
        source = "flowchart LR\nA[Plan] --> B[Ship]"
        options = '{"svg": {"diagram_id": "preview"}}'

        result = engine.render_svg_result(source, options)
        self.assertIs(result, engine.execute.return_value)
        engine.execute.assert_called_once_with(
            types.SimpleNamespace(
                operation_id="svg", source=source, uri=None, options_json=options, control=None
            )
        )

    def test_render_svg_result_propagates_execute_error_with_default_options(self):
        engine = self.sdk.MermanEngine()
        source = "flowchart LR\nA --> B"
        error_type = self.sdk.MermanError.Binding
        error = error_type("engine is closed")
        engine.execute.side_effect = error

        with self.assertRaises(error_type) as caught:
            engine.render_svg_result(source)

        self.assertIs(caught.exception, error)
        engine.execute.assert_called_once_with(
            types.SimpleNamespace(
                operation_id="svg", source=source, uri=None, options_json=None, control=None
            )
        )


if __name__ == "__main__":
    unittest.main()
