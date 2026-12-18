import ast
import inspect
import json
import unittest

import merman
from merman._binding_contract import CONSTRUCTOR_SERVICE_SPECS
from merman._resource_options import BINDING_OPTIONS_SCHEMA_VERSION


CONSTRUCTOR_SERVICE_SPEC_BY_ID = {
    spec["id"]: spec for spec in CONSTRUCTOR_SERVICE_SPECS
}


def valid_catalog():
    return {
        "schema_version": 1,
        "transport_api_version": 8,
        "package_version": "test",
        "options_schema_versions": [BINDING_OPTIONS_SCHEMA_VERSION],
        "payload_schemas": [
            {"id": "binding-result", "version": 1},
            {"id": "operation-metadata", "version": 1},
        ],
        "metadata_ids": [
            "ascii-capabilities",
            "diagram-family-capabilities",
            "lint-rule-catalog",
            "supported-diagrams",
            "supported-themes",
            "theme-catalog",
        ],
        "option_group_ids": [
            "ascii",
            "background",
            "compatibility",
            "environment",
            "fixed_local_offset_minutes",
            "fixed_today",
            "fixed_unix_millis",
            "layout",
            "lint",
            "parse",
            "resources",
            "runtime_policy",
            "site_config",
            "svg",
            "theme",
            "version",
        ],
        "constructor_service_ids": ["host-text-measurement", "icon-registry"],
        "constructor_service_contracts": [
            {
                "id": "host-text-measurement",
                "provided_text_measurement_provider_ids": ["host-callback"],
                "resource_limits": [
                    dict(limit)
                    for limit in CONSTRUCTOR_SERVICE_SPEC_BY_ID[
                        "host-text-measurement"
                    ]["resource_limits"]
                ],
            },
            {
                "id": "icon-registry",
                "provided_text_measurement_provider_ids": [],
                "resource_limits": [
                    dict(limit)
                    for limit in CONSTRUCTOR_SERVICE_SPEC_BY_ID["icon-registry"][
                        "resource_limits"
                    ]
                ],
            },
        ],
        "capabilities": {
            "capability_ids": ["analysis", "ascii", "svg", "system-clock"],
            "output_ids": ["ascii", "svg"],
            "operation_ids": ["analysis-json", "ascii", "semantic-json", "svg"],
            "system_adapter_ids": ["system-clock"],
            "text_measurement": {
                "protocol_version": merman.TEXT_MEASUREMENT_PROTOCOL_VERSION,
                "provider_ids": ["deterministic", "host-callback"],
            },
        },
        "output_contracts": [
            {
                "id": "ascii",
                "media_type": "text/plain; charset=utf-8",
                "system_fonts": None,
                "embedded_images": None,
            },
            {
                "id": "svg",
                "media_type": "image/svg+xml",
                "system_fonts": None,
                "embedded_images": None,
            },
        ],
        "registry": {"diagram_family_count": 35, "diagram_families": ["flowchart"]},
        "resources": {
            "general_binding_default_profile": "interactive",
            "cli_default_profile": "trusted-native",
            "limits": [
                {
                    "id": "max_source_bytes",
                    "phase": "source",
                    "description": "Maximum source size.",
                    "overridable": True,
                    "hard_cap": False,
                    "minimum_value": 1,
                    "operation_ids": [
                        "analysis-json",
                        "ascii",
                        "semantic-json",
                        "svg",
                    ],
                }
            ],
            "profiles": [
                {
                    "id": "interactive",
                    "purpose": "Interactive rendering.",
                    "trust_assumption": "Untrusted input.",
                    "recommended_binding_default": True,
                    "limits": {"max_source_bytes": 1048576},
                },
                {
                    "id": "trusted-native",
                    "purpose": "Trusted native rendering.",
                    "trust_assumption": "Trusted input.",
                    "recommended_binding_default": False,
                    "limits": {"max_source_bytes": None},
                },
            ],
        },
    }


class FakeEngine:
    def __init__(self, catalog):
        self.catalog = catalog
        self.catalog_calls = 0

    def runtime_catalog_json(self):
        self.catalog_calls += 1
        return json.dumps(self.catalog)

    def binding_api_version_v8(self):
        return 8

    def package_version(self):
        return "test"


class RuntimeCatalogTest(unittest.TestCase):
    def test_generated_module_checks_api_signatures_before_callback_registration(self):
        from merman import merman_uniffi

        bindings = ast.parse(inspect.getsource(merman_uniffi))
        expected_checks = [
            "_uniffi_check_contract_api_version",
            "_uniffi_check_api_checksums",
        ]
        checks = [
            statement.value
            for statement in bindings.body
            if isinstance(statement, ast.Expr)
            and isinstance(statement.value, ast.Call)
            and isinstance(statement.value.func, ast.Name)
            and statement.value.func.id in expected_checks
        ]
        self.assertEqual([check.func.id for check in checks], expected_checks)
        registrations = [
            call.lineno
            for call in ast.walk(bindings)
            if isinstance(call, ast.Call)
            and isinstance(call.func, ast.Attribute)
            and call.func.attr.startswith("uniffi_merman_uniffi_fn_init_callback_vtable_")
        ]
        self.assertTrue(registrations, "expected a generated native callback registration")
        self.assertLess(checks[-1].lineno, min(registrations))

    def test_accepts_current_catalog_with_one_atomic_read(self):
        catalog = valid_catalog()
        engine = FakeEngine(catalog)

        parsed = merman.get_runtime_catalog(engine)

        self.assertEqual(parsed, catalog)
        self.assertEqual(parsed["transport_api_version"], 8)
        self.assertEqual(engine.catalog_calls, 1)
        self.assertFalse(hasattr(merman, "get_runtime_contract"))
        self.assertFalse(hasattr(merman, "get_runtime_capability_vocabulary"))
        self.assertFalse(hasattr(merman, "MermanRuntimeContractError"))
        self.assertEqual(
            catalog["options_schema_versions"], [BINDING_OPTIONS_SCHEMA_VERSION]
        )
        self.assertEqual(
            parsed["resources"]["limits"][0]["operation_ids"],
            ["analysis-json", "ascii", "semantic-json", "svg"],
        )
        limit_id = parsed["resources"]["limits"][0]["id"]
        self.assertIs(limit_id, merman.ResourceLimitId.MAX_SOURCE_BYTES)
        self.assertEqual(limit_id.phase, "source")
        self.assertTrue(limit_id.overridable)
        self.assertEqual(limit_id.minimum_value, 1)
        with self.assertRaises(AttributeError):
            limit_id.future_metadata = True
        self.assertIs(
            next(iter(parsed["resources"]["profiles"][0]["limits"])),
            merman.ResourceLimitId.MAX_SOURCE_BYTES,
        )

    def test_loaded_library_advertises_api_eight(self):
        engine = merman.Merman()

        catalog = merman.get_runtime_catalog(engine)

        self.assertEqual(engine.binding_api_version_v8(), 8)
        self.assertEqual(catalog["transport_api_version"], 8)
        self.assertFalse(hasattr(engine, "binding_api_version_v7"))

    def test_rejects_api_seven_catalog_for_api_eight_library(self):
        catalog = valid_catalog()
        catalog["transport_api_version"] = 7

        with self.assertRaisesRegex(
            merman.MermanRuntimeCatalogError,
            "transport_api_version does not match the loaded library",
        ):
            merman.get_runtime_catalog(FakeEngine(catalog))

    def test_accepts_catalog_without_svg_or_text_measurement(self):
        catalog = valid_catalog()
        catalog["capabilities"]["capability_ids"].remove("svg")
        catalog["capabilities"]["output_ids"].remove("svg")
        catalog["capabilities"]["operation_ids"].remove("svg")
        catalog["capabilities"]["text_measurement"] = None
        catalog["constructor_service_ids"] = []
        catalog["constructor_service_contracts"] = []
        catalog["option_group_ids"] = [
            "ascii",
            "compatibility",
            "fixed_local_offset_minutes",
            "fixed_today",
            "fixed_unix_millis",
            "lint",
            "parse",
            "resources",
            "runtime_policy",
            "site_config",
            "theme",
            "version",
        ]
        catalog["output_contracts"] = [
            contract for contract in catalog["output_contracts"] if contract["id"] != "svg"
        ]
        catalog["resources"]["limits"][0]["operation_ids"].remove("svg")

        parsed = merman.get_runtime_catalog(FakeEngine(catalog))

        self.assertNotIn("svg", parsed["capabilities"]["capability_ids"])
        self.assertIsNone(parsed["capabilities"]["text_measurement"])

    def test_rejects_capability_missing_its_generated_implication(self):
        catalog = valid_catalog()
        catalog["capabilities"] = {
            "capability_ids": ["layout-elk"],
            "output_ids": [],
            "operation_ids": ["semantic-json"],
            "system_adapter_ids": [],
            "text_measurement": None,
        }

        with self.assertRaisesRegex(
            merman.MermanRuntimeCatalogError,
            "layout-elk is missing implied capability svg",
        ):
            merman.get_runtime_catalog(FakeEngine(catalog))

    def test_accepts_legacy_catalog_without_additive_discovery_sections(self):
        catalog = valid_catalog()
        del catalog["option_group_ids"]
        del catalog["constructor_service_ids"]
        del catalog["constructor_service_contracts"]

        parsed = merman.get_runtime_catalog(FakeEngine(catalog))

        self.assertEqual(parsed["option_group_ids"], [])
        self.assertEqual(parsed["constructor_service_ids"], [])
        self.assertEqual(parsed["constructor_service_contracts"], [])

    def test_accepts_output_backed_by_an_internal_svg_pipeline(self):
        catalog = valid_catalog()
        catalog["capabilities"] = {
            "capability_ids": ["png"],
            "output_ids": ["png"],
            "operation_ids": ["png", "semantic-json"],
            "system_adapter_ids": [],
            "text_measurement": {
                "protocol_version": merman.TEXT_MEASUREMENT_PROTOCOL_VERSION,
                "provider_ids": ["deterministic", "host-callback"],
            },
        }
        catalog["metadata_ids"] = [
            "diagram-family-capabilities",
            "supported-diagrams",
            "supported-themes",
            "theme-catalog",
        ]
        catalog["option_group_ids"] = [
            "background",
            "compatibility",
            "environment",
            "export_matte",
            "fixed_local_offset_minutes",
            "fixed_today",
            "fixed_unix_millis",
            "layout",
            "parse",
            "raster",
            "resources",
            "runtime_policy",
            "site_config",
            "svg",
            "theme",
            "version",
        ]
        catalog["output_contracts"] = [
            {
                "id": "png",
                "media_type": "image/png",
                "system_fonts": None,
                "embedded_images": None,
            }
        ]
        catalog["resources"]["limits"][0]["operation_ids"] = [
            "png",
            "semantic-json",
        ]

        parsed = merman.get_runtime_catalog(FakeEngine(catalog))

        self.assertEqual(parsed["capabilities"]["capability_ids"], ["png"])
        self.assertEqual(
            parsed["capabilities"]["text_measurement"]["provider_ids"],
            ["deterministic", "host-callback"],
        )

    def test_rejects_internal_svg_pipeline_without_text_measurement(self):
        catalog = valid_catalog()
        catalog["capabilities"] = {
            "capability_ids": ["png"],
            "output_ids": ["png"],
            "operation_ids": ["png", "semantic-json"],
            "system_adapter_ids": [],
            "text_measurement": None,
        }

        with self.assertRaisesRegex(
            merman.MermanRuntimeCatalogError,
            "SVG pipeline requires text measurement",
        ):
            merman.get_runtime_catalog(FakeEngine(catalog))

    def test_rejects_constructor_service_without_its_provider(self):
        catalog = valid_catalog()
        catalog["capabilities"]["text_measurement"]["provider_ids"] = ["deterministic"]

        with self.assertRaisesRegex(
            merman.MermanRuntimeCatalogError,
            "unavailable text measurement provider",
        ):
            merman.get_runtime_catalog(FakeEngine(catalog))

    def test_accepts_metadata_subsets_and_rejects_unavailable_metadata_or_option_drift(self):
        missing_metadata = valid_catalog()
        missing_metadata["metadata_ids"].remove("lint-rule-catalog")
        parsed = merman.get_runtime_catalog(FakeEngine(missing_metadata))
        self.assertNotIn("lint-rule-catalog", parsed["metadata_ids"])

        extra_metadata = valid_catalog()
        extra_metadata["capabilities"]["capability_ids"].remove("ascii")
        extra_metadata["capabilities"]["output_ids"].remove("ascii")
        extra_metadata["capabilities"]["operation_ids"].remove("ascii")
        extra_metadata["output_contracts"].pop(0)
        extra_metadata["resources"]["limits"][0]["operation_ids"].remove("ascii")
        extra_metadata["option_group_ids"].remove("ascii")

        missing_option = valid_catalog()
        missing_option["option_group_ids"].remove("version")

        extra_option = valid_catalog()
        extra_option["option_group_ids"] = sorted([*extra_option["option_group_ids"], "jpeg"])

        for catalog in [
            extra_metadata,
            missing_option,
            extra_option,
        ]:
            with self.subTest(catalog=catalog):
                with self.assertRaisesRegex(
                    merman.MermanRuntimeCatalogError,
                    "requires capability|capability closure",
                ):
                    merman.get_runtime_catalog(FakeEngine(catalog))

    def test_rejects_known_operation_relation_drift(self):
        missing_capability = valid_catalog()
        missing_capability["capabilities"]["capability_ids"].remove("svg")

        missing_output = valid_catalog()
        missing_output["capabilities"]["output_ids"].remove("svg")

        for catalog in [missing_capability, missing_output]:
            with self.subTest(catalog=catalog):
                with self.assertRaisesRegex(
                    merman.MermanRuntimeCatalogError,
                    "runtime operation svg is missing",
                ):
                    merman.get_runtime_catalog(FakeEngine(catalog))

    def test_theme_operations_require_svg_capability(self):
        for operation in ("export-theme-preset", "resolve-theme"):
            with self.subTest(operation=operation):
                catalog = valid_catalog()
                capabilities = catalog["capabilities"]
                capabilities["operation_ids"] = sorted([
                    *capabilities["operation_ids"], operation,
                ])
                parsed = merman.get_runtime_catalog(FakeEngine(catalog))
                self.assertIn(operation, parsed["capabilities"]["operation_ids"])

                capabilities["capability_ids"].remove("svg")
                capabilities["output_ids"].remove("svg")
                capabilities["operation_ids"].remove("svg")
                capabilities["text_measurement"] = None
                with self.assertRaisesRegex(
                    merman.MermanRuntimeCatalogError,
                    f"runtime operation {operation} is missing capability svg",
                ):
                    merman.get_runtime_catalog(FakeEngine(catalog))

    def test_rejects_missing_or_mismatched_constructor_service_pairs(self):
        missing_contracts = valid_catalog()
        del missing_contracts["constructor_service_contracts"]

        missing_ids = valid_catalog()
        del missing_ids["constructor_service_ids"]

        mismatched_ids = valid_catalog()
        mismatched_ids["constructor_service_ids"] = ["future-service"]

        for catalog in [missing_contracts, missing_ids, mismatched_ids]:
            with self.subTest(catalog=catalog):
                with self.assertRaisesRegex(
                    merman.MermanRuntimeCatalogError,
                    "constructor service",
                ):
                    merman.get_runtime_catalog(FakeEngine(catalog))

    def test_rejects_present_known_constructor_service_subsets(self):
        icon_only = valid_catalog()
        icon_only["constructor_service_ids"] = ["icon-registry"]
        icon_only["constructor_service_contracts"] = [
            icon_only["constructor_service_contracts"][1]
        ]
        icon_only["capabilities"]["text_measurement"]["provider_ids"] = ["deterministic"]

        empty = valid_catalog()
        empty["constructor_service_ids"] = []
        empty["constructor_service_contracts"] = []
        empty["capabilities"]["text_measurement"]["provider_ids"] = ["deterministic"]

        for catalog in [icon_only, empty]:
            with self.subTest(catalog=catalog):
                with self.assertRaisesRegex(
                    merman.MermanRuntimeCatalogError,
                    "do not match the transport exposure",
                ):
                    merman.get_runtime_catalog(FakeEngine(catalog))

    def test_rejects_invalid_constructor_service_provider_ownership(self):
        missing_owner = valid_catalog()
        missing_owner["constructor_service_contracts"][0][
            "provided_text_measurement_provider_ids"
        ] = []

        wrong_owner = valid_catalog()
        wrong_owner["constructor_service_ids"] = [
            "future-service",
            "host-text-measurement",
            "icon-registry",
        ]
        wrong_owner["constructor_service_contracts"].insert(
            0,
            {
                "id": "future-service",
                "provided_text_measurement_provider_ids": ["host-callback"],
                "resource_limits": [],
            },
        )
        wrong_owner["constructor_service_contracts"][1][
            "provided_text_measurement_provider_ids"
        ] = []

        unavailable_provider = valid_catalog()
        unavailable_provider["constructor_service_contracts"][0][
            "provided_text_measurement_provider_ids"
        ] = ["future-provider", "host-callback"]

        for catalog in [missing_owner, wrong_owner, unavailable_provider]:
            with self.subTest(catalog=catalog):
                with self.assertRaisesRegex(
                    merman.MermanRuntimeCatalogError,
                    "provider|owner",
                ):
                    merman.get_runtime_catalog(FakeEngine(catalog))

    def test_rejects_invalid_constructor_service_resource_limit_shapes(self):
        base_limit = {
            "id": "max_future_items",
            "phase": "construction",
            "unit": "items",
            "description": "Maximum future items.",
            "value": 16,
        }
        missing_field = valid_catalog()
        missing_field["constructor_service_contracts"][0]["resource_limits"] = [
            {key: value for key, value in base_limit.items() if key != "unit"}
        ]

        invalid_value = valid_catalog()
        invalid_value["constructor_service_contracts"][0]["resource_limits"] = [
            {**base_limit, "value": -1}
        ]

        unsafe_value = valid_catalog()
        unsafe_value["constructor_service_contracts"][0]["resource_limits"] = [
            {**base_limit, "value": (1 << 53)}
        ]

        invalid_id = valid_catalog()
        invalid_id["constructor_service_contracts"][0]["resource_limits"] = [
            {**base_limit, "id": "Bad ID"}
        ]

        unsorted = valid_catalog()
        unsorted["constructor_service_contracts"][0]["resource_limits"] = [
            base_limit,
            {**base_limit, "id": "another_limit"},
        ]

        for catalog in [missing_field, invalid_value, unsafe_value, invalid_id, unsorted]:
            with self.subTest(catalog=catalog):
                with self.assertRaisesRegex(
                    merman.MermanRuntimeCatalogError,
                    "resource limit",
                ):
                    merman.get_runtime_catalog(FakeEngine(catalog))

    def test_rejects_missing_or_mutated_known_constructor_resource_limits(self):
        missing = valid_catalog()
        missing["constructor_service_contracts"][1]["resource_limits"].pop(0)

        mutated = valid_catalog()
        mutated_limit = mutated["constructor_service_contracts"][1][
            "resource_limits"
        ][0]
        mutated_limit["value"] += 1

        for catalog in [missing, mutated]:
            with self.subTest(catalog=catalog):
                with self.assertRaisesRegex(
                    merman.MermanRuntimeCatalogError,
                    "known resource limits",
                ):
                    merman.get_runtime_catalog(FakeEngine(catalog))

    def test_rejects_catalog_without_current_options_schema(self):
        catalog = valid_catalog()
        catalog["options_schema_versions"] = [1]

        with self.assertRaisesRegex(
            merman.MermanRuntimeCatalogError,
            "current Options JSON schema",
        ):
            merman.get_runtime_catalog(FakeEngine(catalog))

    def test_rejects_missing_or_wrong_version_known_payload_schema(self):
        missing = valid_catalog()
        missing["payload_schemas"] = [{"id": "binding-result", "version": 1}]

        wrong_version = valid_catalog()
        wrong_version["payload_schemas"][1]["version"] = 2

        for catalog in [missing, wrong_version]:
            with self.subTest(catalog=catalog):
                with self.assertRaisesRegex(
                    merman.MermanRuntimeCatalogError,
                    "runtime payload schema",
                ):
                    merman.get_runtime_catalog(FakeEngine(catalog))

    def test_accepts_unknown_future_ids_and_additive_fields(self):
        catalog = valid_catalog()
        catalog["payload_schemas"].insert(
            1, {"id": "future-payload", "version": 9}
        )
        catalog["future_root_metadata"] = {}
        catalog["future_ratio"] = 0.5
        catalog["registry"]["future_registry_metadata"] = True
        catalog["resources"]["future_resource_metadata"] = True
        capabilities = catalog["capabilities"]
        capabilities["future_capability_metadata"] = {}
        capabilities["capability_ids"] = [
            "analysis",
            "ascii",
            "future-capability",
            "svg",
            "system-clock",
        ]
        capabilities["output_ids"] = ["ascii", "future-output", "svg"]
        catalog["output_contracts"].insert(
            1,
            {
                "id": "future-output",
                "media_type": "application/octet-stream",
                "system_fonts": None,
                "embedded_images": None,
                "future_output_metadata": True,
            },
        )
        capabilities["operation_ids"] = [
            "analysis-json",
            "ascii",
            "future-operation",
            "semantic-json",
            "svg",
        ]
        capabilities["text_measurement"]["provider_ids"] = [
            "deterministic",
            "future-provider",
            "host-callback",
        ]
        capabilities["text_measurement"]["future_measurement_metadata"] = True
        catalog["metadata_ids"].insert(2, "future-metadata")
        catalog["option_group_ids"] = sorted([*catalog["option_group_ids"], "future-option-group"])
        catalog["constructor_service_ids"].insert(0, "future-service")
        catalog["constructor_service_contracts"].insert(
            0,
            {
                "id": "future-service",
                "provided_text_measurement_provider_ids": ["future-provider"],
                "resource_limits": [
                    {
                        "id": "future-constructor-limit",
                        "phase": "construction",
                        "unit": "items",
                        "description": "Maximum future items.",
                        "value": 0,
                        "future_limit_metadata": {"version": 1},
                    }
                ],
                "future_service_metadata": {"version": 1},
            },
        )
        icon_contract = next(
            contract
            for contract in catalog["constructor_service_contracts"]
            if contract["id"] == "icon-registry"
        )
        icon_contract["resource_limits"].append(
            {
                "id": "zz_future_constructor_limit",
                "phase": "icon_registry_future",
                "unit": "items",
                "description": "Future additive constructor limit.",
                "value": 1,
            }
        )
        catalog["resources"]["limits"][0]["future_limit_metadata"] = True
        catalog["resources"]["limits"].append(
            {
                "id": "future_limit",
                "phase": "future_phase",
                "description": "Maximum future work.",
                "overridable": False,
                "hard_cap": False,
                "minimum_value": 0,
                "operation_ids": ["future-operation"],
                "future_limit_metadata": {"version": 1},
            }
        )
        for profile in catalog["resources"]["profiles"]:
            profile["limits"]["future_limit"] = None
        catalog["resources"]["profiles"][0]["future_profile_metadata"] = True

        parsed = merman.get_runtime_catalog(FakeEngine(catalog))
        self.assertEqual(parsed, catalog)
        self.assertEqual(parsed["future_ratio"], 0.5)
        future_limit = parsed["resources"]["limits"][1]
        self.assertIsInstance(future_limit["id"], merman.ResourceLimitId)
        self.assertEqual(future_limit["id"].id, "future_limit")
        self.assertFalse(future_limit["id"].is_known)
        self.assertEqual(future_limit["future_limit_metadata"], {"version": 1})
        for profile in parsed["resources"]["profiles"]:
            future_profile_id = next(
                limit_id for limit_id in profile["limits"] if limit_id == "future_limit"
            )
            self.assertIsInstance(future_profile_id, merman.ResourceLimitId)
            self.assertFalse(future_profile_id.is_known)

    def test_public_star_export_has_no_removed_runtime_names(self):
        exported = {}
        exec("from merman import *", exported)
        self.assertIn("get_runtime_catalog", exported)
        self.assertNotIn("get_runtime_contract", exported)
        self.assertNotIn("get_runtime_capability_vocabulary", exported)

    def test_public_diagnostic_dtos_are_generated_top_level_exports(self):
        from merman import MermanDiagnosticErrorDetails, MermanDiagnosticSpan
        from merman.merman_uniffi import (
            MermanDiagnosticErrorDetails as GeneratedDiagnosticErrorDetails,
            MermanDiagnosticSpan as GeneratedDiagnosticSpan,
        )

        self.assertIs(MermanDiagnosticErrorDetails, GeneratedDiagnosticErrorDetails)
        self.assertIs(MermanDiagnosticSpan, GeneratedDiagnosticSpan)
        self.assertIn("MermanDiagnosticErrorDetails", merman.__all__)
        self.assertIn("MermanDiagnosticSpan", merman.__all__)

    def test_public_ascii_output_plan_is_a_generated_top_level_export(self):
        from merman import MermanAsciiOutputPlan
        from merman.merman_uniffi import (
            MermanAsciiOutputPlan as GeneratedAsciiOutputPlan,
        )

        exported = {}
        exec("from merman import *", exported)

        self.assertIs(MermanAsciiOutputPlan, GeneratedAsciiOutputPlan)
        self.assertIs(exported["MermanAsciiOutputPlan"], GeneratedAsciiOutputPlan)
        self.assertIn("MermanAsciiOutputPlan", merman.__all__)

    def test_public_star_export_includes_resource_options_api(self):
        exported = {}
        exec("from merman import *", exported)

        self.assertIs(exported["ResourceProfile"], merman.ResourceProfile)
        self.assertIs(exported["ResourceLimitId"], merman.ResourceLimitId)
        self.assertIs(exported["ResourceOverrideId"], merman.ResourceOverrideId)
        options = (
            exported["ResourceOptionsBuilder"]()
            .profile(exported["ResourceProfile"].CONSTRAINED)
            .limit(exported["ResourceOverrideId"].MAX_SOURCE_BYTES, 4096)
            .build()
        )
        self.assertEqual(
            json.loads(options.to_options_json()),
            {
                "resources": {
                    "limits": {"max_source_bytes": 4096},
                    "profile": "constrained",
                },
                "version": BINDING_OPTIONS_SCHEMA_VERSION,
            },
        )

    def test_rejects_missing_or_wrong_catalog_identity(self):
        cases = []
        missing = valid_catalog()
        del missing["resources"]
        cases.append(missing)

        missing_output_contracts = valid_catalog()
        del missing_output_contracts["output_contracts"]
        cases.append(missing_output_contracts)

        missing_options_schemas = valid_catalog()
        del missing_options_schemas["options_schema_versions"]
        cases.append(missing_options_schemas)

        missing_payload_schemas = valid_catalog()
        del missing_payload_schemas["payload_schemas"]
        cases.append(missing_payload_schemas)

        missing_metadata_ids = valid_catalog()
        del missing_metadata_ids["metadata_ids"]
        cases.append(missing_metadata_ids)

        wrong_schema = valid_catalog()
        wrong_schema["schema_version"] = 2
        cases.append(wrong_schema)

        boolean_schema = valid_catalog()
        boolean_schema["schema_version"] = True
        cases.append(boolean_schema)

        wrong_transport = valid_catalog()
        wrong_transport["transport_api_version"] = 2
        cases.append(wrong_transport)

        wrong_package = valid_catalog()
        wrong_package["package_version"] = "other"
        cases.append(wrong_package)

        for catalog in cases:
            with self.subTest(catalog=catalog):
                with self.assertRaises(merman.MermanRuntimeCatalogError):
                    merman.get_runtime_catalog(FakeEngine(catalog))

    def test_rejects_duplicate_unsorted_or_invalid_ids(self):
        duplicate = valid_catalog()
        duplicate["capabilities"]["operation_ids"] = ["svg", "svg"]

        unsorted = valid_catalog()
        unsorted["capabilities"]["capability_ids"] = ["svg", "analysis"]

        invalid = valid_catalog()
        invalid["capabilities"]["capability_ids"] = ["analysis", "Bad ID"]

        for catalog in [duplicate, unsorted, invalid]:
            with self.subTest(catalog=catalog):
                with self.assertRaises(merman.MermanRuntimeCatalogError):
                    merman.get_runtime_catalog(FakeEngine(catalog))

    def test_rejects_invalid_nested_runtime_catalog_identifiers(self):
        invalid_resource_limit = valid_catalog()
        invalid_resource_limit["resources"]["limits"][0]["id"] = "Bad ID"
        for profile in invalid_resource_limit["resources"]["profiles"]:
            value = profile["limits"].pop("max_source_bytes")
            profile["limits"]["Bad ID"] = value

        invalid_resource_profile = valid_catalog()
        invalid_resource_profile["resources"]["profiles"][0]["id"] = "Bad ID"
        invalid_resource_profile["resources"]["general_binding_default_profile"] = (
            "Bad ID"
        )

        invalid_system_font = valid_catalog()
        invalid_system_font["output_contracts"][1]["system_fonts"] = {
            "source_id": "Bad ID",
            "discovery": "first-use",
            "cache_scope": "process-global",
            "host_dependent": True,
            "caller_configurable": False,
            "resource_bounded": False,
        }

        for catalog in [
            invalid_resource_limit,
            invalid_resource_profile,
            invalid_system_font,
        ]:
            with self.subTest(catalog=catalog):
                with self.assertRaises(merman.MermanRuntimeCatalogError):
                    merman.get_runtime_catalog(FakeEngine(catalog))

    def test_rejects_invalid_local_capability_relations(self):
        output_without_operation = valid_catalog()
        output_without_operation["capabilities"]["operation_ids"].remove("svg")

        adapter_without_capability = valid_catalog()
        adapter_without_capability["capabilities"]["capability_ids"].remove(
            "system-clock"
        )

        for catalog in [output_without_operation, adapter_without_capability]:
            with self.subTest(catalog=catalog):
                with self.assertRaises(merman.MermanRuntimeCatalogError):
                    merman.get_runtime_catalog(FakeEngine(catalog))

    def test_rejects_invalid_output_contracts(self):
        mismatched_ids = valid_catalog()
        mismatched_ids["output_contracts"].pop()

        invalid_fonts = valid_catalog()
        invalid_fonts["output_contracts"][1]["system_fonts"] = {
            "source_id": "host-system",
            "discovery": "first-use",
            "cache_scope": "process-global",
            "host_dependent": "true",
            "caller_configurable": False,
            "resource_bounded": False,
        }

        invalid_images = valid_catalog()
        invalid_images["output_contracts"][1]["embedded_images"] = {
            "source_ids": ["data-url"],
            "filesystem_access": False,
            "network_access": False,
            "caller_configurable": False,
            "limits": {
                "max_bytes_per_image": 0,
                "max_total_bytes": None,
                "max_pixels_per_image": None,
                "max_total_pixels": None,
            },
        }

        for catalog in [mismatched_ids, invalid_fonts, invalid_images]:
            with self.subTest(catalog=catalog):
                with self.assertRaises(merman.MermanRuntimeCatalogError):
                    merman.get_runtime_catalog(FakeEngine(catalog))

    def test_rejects_invalid_text_measurement_boundary(self):
        missing = valid_catalog()
        missing["capabilities"]["text_measurement"] = None

        without_svg = valid_catalog()
        without_svg["capabilities"]["capability_ids"].remove("svg")
        without_svg["capabilities"]["output_ids"].remove("svg")
        without_svg["capabilities"]["operation_ids"].remove("svg")
        without_svg["output_contracts"].pop()

        wrong_protocol = valid_catalog()
        wrong_protocol["capabilities"]["text_measurement"]["protocol_version"] += 1

        missing_deterministic = valid_catalog()
        missing_deterministic["capabilities"]["text_measurement"]["provider_ids"] = [
            "host-callback"
        ]

        for catalog in [missing, without_svg, wrong_protocol, missing_deterministic]:
            with self.subTest(catalog=catalog):
                with self.assertRaises(merman.MermanRuntimeCatalogError):
                    merman.get_runtime_catalog(FakeEngine(catalog))

    def test_registry_preserves_exact_logical_family_names(self):
        catalog = valid_catalog()
        catalog["registry"]["diagram_families"] = ["flowchart", "gitGraph", "treeView"]
        result = merman.get_runtime_catalog(FakeEngine(catalog))
        self.assertEqual(result["registry"]["diagram_families"], ["flowchart", "gitGraph", "treeView"])

    def test_registry_rejects_invalid_family_sets(self):
        for families in [None, ["flowchart", "flowchart"], ["sequence", "flowchart"], [42], [""]]:
            with self.subTest(families=families):
                catalog = valid_catalog()
                catalog["registry"]["diagram_families"] = families
                with self.assertRaises(merman.MermanRuntimeCatalogError):
                    merman.get_runtime_catalog(FakeEngine(catalog))

    def test_rejects_invalid_registry_and_resource_shapes(self):
        negative_registry = valid_catalog()
        negative_registry["registry"]["diagram_family_count"] = -1

        invalid_resource_limit = valid_catalog()
        invalid_resource_limit["resources"]["limits"][0]["hard_cap"] = "false"

        invalid_profile_limit = valid_catalog()
        invalid_profile_limit["resources"]["profiles"][0]["limits"][
            "max_source_bytes"
        ] = -1

        missing_limit_operations = valid_catalog()
        del missing_limit_operations["resources"]["limits"][0]["operation_ids"]

        hard_cap_is_overridable = valid_catalog()
        hard_cap_is_overridable["resources"]["limits"][0]["hard_cap"] = True

        hard_cap_is_unbounded = valid_catalog()
        hard_cap_is_unbounded["resources"]["limits"][0]["hard_cap"] = True
        hard_cap_is_unbounded["resources"]["limits"][0]["overridable"] = False
        hard_cap_is_unbounded["resources"]["profiles"][1]["limits"][
            "max_source_bytes"
        ] = None

        unknown_default_profile = valid_catalog()
        unknown_default_profile["resources"]["cli_default_profile"] = "missing"

        nonrecommended_binding_default = valid_catalog()
        nonrecommended_binding_default["resources"][
            "general_binding_default_profile"
        ] = "trusted-native"

        multiple_recommended_profiles = valid_catalog()
        multiple_recommended_profiles["resources"]["profiles"][1][
            "recommended_binding_default"
        ] = True

        duplicate_profile = valid_catalog()
        duplicate_profile["resources"]["profiles"].append(
            duplicate_profile["resources"]["profiles"][0].copy()
        )

        for catalog in [
            negative_registry,
            invalid_resource_limit,
            invalid_profile_limit,
            missing_limit_operations,
            hard_cap_is_overridable,
            hard_cap_is_unbounded,
            unknown_default_profile,
            nonrecommended_binding_default,
            multiple_recommended_profiles,
            duplicate_profile,
        ]:
            with self.subTest(catalog=catalog):
                with self.assertRaises(merman.MermanRuntimeCatalogError):
                    merman.get_runtime_catalog(FakeEngine(catalog))

    def test_rejects_invalid_json(self):
        engine = FakeEngine(valid_catalog())
        engine.runtime_catalog_json = lambda: "{"
        with self.assertRaises(merman.MermanRuntimeCatalogError):
            merman.get_runtime_catalog(engine)


if __name__ == "__main__":
    unittest.main()
