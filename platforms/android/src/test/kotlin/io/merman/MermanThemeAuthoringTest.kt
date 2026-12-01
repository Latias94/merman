package io.merman

import java.lang.reflect.Modifier
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test

class MermanThemeAuthoringTest {
    @Test
    fun themeDocumentPreservesOriginalTextAndSnapshotsObjectEdits() {
        val original = "{\r\n  \"schema_version\": 2, \"name\": \"雪\"\r\n}\r\n"
        val document = MermanThemeDocument.fromJsonText(original)
        val edit = document.jsonObject
        edit.put("name", "Edited")
        val edited = MermanThemeDocument.fromJson(edit)
        edit.put("name", "Later")

        assertEquals(original, document.jsonText)
        assertEquals("雪", document.jsonObject.getString("name"))
        assertEquals("Edited", edited.jsonObject.getString("name"))

        val malformed = "{\n  \"schema_version\": ]\n}"
        val rawMalformed = MermanThemeDocument.fromJsonText(malformed)
        assertEquals(malformed, rawMalformed.jsonText)
        assertThrowsMermanException { rawMalformed.jsonObject }
        assertThrowsMermanException { MermanThemeDocument.fromJsonText("[]").jsonObject }
        assertThrowsMermanException {
            MermanThemeDocument.fromJsonText("""{"schema_version":2} trailing""").jsonObject
        }
    }

    @Test
    fun themeAppearanceParsesValidWireValuesAndRejectsUnknown() {
        assertEquals(MermanThemeAppearance.LIGHT, MermanThemeAppearance.fromWireValue("light"))
        assertEquals(MermanThemeAppearance.DARK, MermanThemeAppearance.fromWireValue("dark"))
        try {
            MermanThemeAppearance.fromWireValue("sepia")
            fail("expected IllegalArgumentException for unknown appearance")
        } catch (_: IllegalArgumentException) {
            // expected
        }
    }

    @Test
    fun themeResolutionSuccessPreservesFieldsAndIsolatesMutations() {
        val resolved = JSONObject().put("appearance", "dark")
        val notice = JSONObject().put("kind", "future_notice").put("value", true)
        val expanded = JSONObject().put("schema_version", 2).put("id", "custom-expanded")
        val fixed = JSONObject().put("schema_version", 2).put("id", "custom-fixed")
        val contrastRow = JSONObject()
            .put("foreground", "text.primary")
            .put("background", "surface.canvas")
            .put("ratio", 8.5)
        val input = JSONObject()
            .put("ok", true)
            .put("resolved", resolved)
            .put("notices", JSONArray().put(notice))
            .put("contrast_grade", "AA")
            .put("contrast_rows", JSONArray().put(contrastRow))
            .put("expanded_document", expanded)
            .put("fixed_document", fixed)
            .put("future_field", 42)

        val resolution = MermanThemeResolution.fromJson(input)

        // Mutate original caller JSON objects after construction.
        resolved.put("appearance", "light")
        notice.put("kind", "mutated")
        input.put("future_field", 99)

        assertTrue(resolution is MermanThemeResolution.Success)
        val success = resolution as MermanThemeResolution.Success
        assertEquals("dark", success.resolved.getString("appearance"))
        assertEquals("future_notice", success.notices.single().getString("kind"))
        assertEquals("AA", success.contrastGrade)
        assertEquals("text.primary", success.contrastRows?.single()?.getString("foreground"))
        assertEquals("custom-expanded", success.expandedDocument?.jsonObject?.getString("id"))
        assertEquals("custom-fixed", success.fixedDocument?.jsonObject?.getString("id"))
        assertEquals(42, success.jsonObject.getInt("future_field"))

        // Mutate returned snapshots and verify internal state remains unchanged.
        success.resolved.put("appearance", "changed")
        success.notices.single().put("kind", "changed")
        success.jsonObject.put("future_field", 0)
        assertEquals("dark", success.resolved.getString("appearance"))
        assertEquals("future_notice", success.notices.single().getString("kind"))
        assertEquals(42, success.jsonObject.getInt("future_field"))
    }

    @Test
    fun themeResolutionDiagnosticPreservesMessageAndNullableLocations() {
        val diagnostic = MermanThemeResolution.fromJsonText(
            """{"ok":false,"message":"invalid theme","path":"seed.accent","line":3,"column":14}""",
        )
        assertTrue(diagnostic is MermanThemeResolution.Diagnostic)
        val parsed = diagnostic as MermanThemeResolution.Diagnostic
        assertEquals("invalid theme", parsed.message)
        assertEquals("seed.accent", parsed.path)
        assertEquals(3, parsed.line)
        assertEquals(14, parsed.column)

        val noLocation = MermanThemeResolution.fromJsonText(
            """{"ok":false,"message":"bad doc","path":null,"line":null,"column":null}""",
        ) as MermanThemeResolution.Diagnostic
        assertNull(noLocation.path)
        assertNull(noLocation.line)
        assertNull(noLocation.column)
    }

    @Test
    fun themeResolutionRejectsMalformedResponses() {
        val invalidPayloads = listOf(
            """{"ok":"true","resolved":{},"notices":[]}""",
            """{"ok":1,"resolved":{},"notices":[]}""",
            """{"ok":true,"resolved":[],"notices":[]}""",
            """{"ok":true,"resolved":{},"notices":["invalid"]}""",
            """{"ok":true,"resolved":{},"notices":[],"contrast_grade":42}""",
            """{"ok":true,"resolved":{},"notices":[],"contrast_rows":"not-array"}""",
            """{"ok":true,"resolved":{},"notices":[],"contrast_rows":["not-object"]}""",
            """{"ok":true,"resolved":{},"notices":[],"expanded_document":"not-object"}""",
            """{"ok":false,"message":"invalid theme","line":"3"}""",
            """{"ok":false,"message":"invalid theme","line":true}""",
            """{"ok":false,"message":"invalid theme","line":3.5}""",
            """{"ok":false,"message":123}""",
            """[]""",
            """{"ok":true,"resolved":{},"notices":[]} trailing""",
        )
        for (payload in invalidPayloads) {
            assertThrowsMermanException { MermanThemeResolution.fromJsonText(payload) }
        }
    }

    @Test
    fun resolveThemeRequestEncodingAndTransportWiring() {
        val document = MermanThemeDocument.fromJsonText("""{"schema_version":2,"extends":"studio"}""")
        val defaultPayload = JSONObject(
            buildResolveThemeRequestJson(document, MermanThemeResolveOptions()),
        )
        assertEquals(document.jsonText, defaultPayload.getString("document"))
        assertFalse(defaultPayload.has("appearance"))
        assertFalse(defaultPayload.has("auto_fix_contrast"))
        assertFalse(defaultPayload.has("expand"))

        val fullPayload = JSONObject(
            buildResolveThemeRequestJson(
                document,
                MermanThemeResolveOptions(
                    appearance = MermanThemeAppearance.DARK,
                    autoFixContrast = true,
                    expand = true,
                ),
            ),
        )
        assertEquals("dark", fullPayload.getString("appearance"))
        assertTrue(fullPayload.getBoolean("auto_fix_contrast"))
        assertTrue(fullPayload.getBoolean("expand"))

        var capturedOp: String? = null
        var capturedSource: String? = null
        val exported = exportThemePresetWith("studio") { op, src ->
            capturedOp = op
            capturedSource = src
            fakeResult(op, """{"schema_version":2,"id":"studio"}""")
        }
        assertEquals("export-theme-preset", capturedOp)
        assertEquals("studio", capturedSource)
        assertEquals("studio", exported.jsonObject.getString("id"))

        val resolved = resolveThemeWith(
            exported,
            MermanThemeResolveOptions(appearance = MermanThemeAppearance.DARK, expand = true),
        ) { op, src ->
            capturedOp = op
            capturedSource = src
            fakeResult(
                op,
                """{"ok":true,"resolved":{"appearance":"dark"},"notices":[],"contrast_grade":"AAA","expanded_document":{"schema_version":2,"id":"studio"}}""",
            )
        }
        assertEquals("resolve-theme", capturedOp)
        assertNotNull(capturedSource)
        assertEquals("dark", JSONObject(capturedSource!!).getString("appearance"))
        assertTrue(resolved is MermanThemeResolution.Success)
        assertEquals("AAA", (resolved as MermanThemeResolution.Success).contrastGrade)
    }

    @Test
    fun statelessAndReusableClientsExposeTypedThemeAuthoringApi() {
        for (target in listOf(Merman::class.java, MermanEngine::class.java)) {
            val publicNames = target.declaredMethods
                .filter { Modifier.isPublic(it.modifiers) }
                .map { it.name }
                .toSet()
            assertTrue(
                "${target.simpleName} must expose exportThemePreset",
                "exportThemePreset" in publicNames,
            )
            assertTrue(
                "${target.simpleName} must expose resolveTheme",
                "resolveTheme" in publicNames,
            )
        }
    }

    private fun fakeResult(operationId: String, utf8Json: String): MermanOperationResult {
        val bytes = utf8Json.toByteArray(Charsets.UTF_8)
        val metadataJson =
            """{"version":1,"operation_id":"$operationId","media_type":"application/json","runtime_policy":"deterministic","byte_length":${bytes.size},"output_plan":null}"""
        return MermanOperationResult(
            operationId = operationId,
            mediaType = "application/json",
            data = bytes,
            metadataJson = metadataJson,
        )
    }

    private fun assertThrowsMermanException(block: () -> Unit) {
        try {
            block()
            fail("expected MermanException")
        } catch (_: MermanException) {
            // expected
        }
    }
}
