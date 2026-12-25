package io.merman

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Test

class MermanSvgOptionsTest {
    @Test
    fun mixedFamilyKeepsLayoutOptional() {
        val defaults = JSONObject(MermanSvgOptions.mixedFamily().toOptionsJson())
        assertEquals(setOf("version", "svg"), defaults.keys().asSequence().toSet())
        assertEquals("auto", defaults.getJSONObject("svg").getString("profile"))
        val legacy = JSONObject(MermanSvgOptions.mixedFamily(false, "mermaid-12").toOptionsJson())
        assertEquals(false, legacy.getJSONObject("layout").getBoolean("prefer_shoal"))
        assertEquals("mermaid-12", legacy.getString("compatibility"))
        val request = MermanSvgOptions.configured(layoutBackend = MermanLayoutBackend.DAGRE, preferShoal = true)
        val layout = JSONObject(request.toOptionsJson()).getJSONObject("layout")
        assertEquals("dagre", layout.getString("backend"))
        assertEquals(true, layout.getBoolean("prefer_shoal"))
    }

    @Test
    fun profilesEmitOnlyTheSvgGroup() {
        val empty = JSONObject(MermanSvgOptions().toOptionsJson())
        assertEquals(setOf("version"), empty.keys().asSequence().toSet())
        assertEquals(4, empty.getInt("version"))

        val profiles = mapOf(
            MermanSvgProfile.PARITY to "parity",
            MermanSvgProfile.COMPACT to "compact",
            MermanSvgProfile.AUTO to "auto",
        )
        for ((profile, id) in profiles) {
            val options = JSONObject(MermanSvgOptions(profile = profile).toOptionsJson())
            assertEquals(setOf("version", "svg"), options.keys().asSequence().toSet())
            assertEquals(id, options.getJSONObject("svg").getString("profile"))
        }
    }

    @Test
    fun layoutBackendsEmitTheOptionsJsonIds() {
        val backends = mapOf(
            MermanLayoutBackend.DAGRE to "dagre",
            MermanLayoutBackend.ELK to "elk",
            MermanLayoutBackend.CYTOSCAPE to "cose-bilkent",
            MermanLayoutBackend.SHOAL to "shoal",
            MermanLayoutBackend.GRID to "grid",
            MermanLayoutBackend.LAYERED to "layered",
        )
        for ((backend, id) in backends) {
            val options = JSONObject(MermanSvgOptions(layoutBackend = backend).toOptionsJson())
            assertEquals(setOf("version", "layout"), options.keys().asSequence().toSet())
            assertEquals(id, options.getJSONObject("layout").getString("backend"))
        }
        val both = JSONObject(MermanSvgOptions(MermanSvgProfile.AUTO, MermanLayoutBackend.SHOAL).toOptionsJson())
        assertEquals("auto", both.getJSONObject("svg").getString("profile"))
        assertEquals("shoal", both.getJSONObject("layout").getString("backend"))
    }

    @Test
    fun typedCompatibilityBuilderAndBaseOptionsMergePreserveSiblings() {
        val base = """{"svg":{"diagram_id":"preview"},"layout":{"container_width":640},"site_config":{"theme":"neutral"}}"""
        val built = JSONObject(
            MermanSvgOptions.build {
                profile = MermanSvgProfile.COMPACT
                layoutBackend = MermanLayoutBackend.SHOAL
                preferShoal = true
                compatibility = MermanCompatibility.MERMAID_12
                drawListExpandMarkers = true
                theme = "studio"
                background = "transparent"
                fitWidth = true
                baseOptionsJson = base
            }.toOptionsJson(),
        )
        assertEquals(4, built.getInt("version"))
        assertEquals("mermaid-12", built.getString("compatibility"))
        assertEquals("studio", built.getString("theme"))
        assertEquals("transparent", built.getString("background"))
        assertEquals("preview", built.getJSONObject("svg").getString("diagram_id"))
        assertEquals("compact", built.getJSONObject("svg").getString("profile"))
        assertEquals(640, built.getJSONObject("layout").getInt("container_width"))
        assertEquals("shoal", built.getJSONObject("layout").getString("backend"))
        assertEquals(true, built.getJSONObject("layout").getBoolean("prefer_shoal"))
        assertEquals("fit-width", built.getJSONObject("layout").getString("adaptation"))
        assertEquals(true, built.getJSONObject("draw_list").getBoolean("expand_markers"))
        assertEquals("neutral", built.getJSONObject("site_config").getString("theme"))

        val typedMixed = JSONObject(
            MermanSvgOptions.mixedFamily(false, MermanCompatibility.MERMAID_13)
                .withFitWidth(false)
                .withDrawListExpandMarkers(false)
                .toOptionsJson(),
        )
        assertEquals("mermaid-13", typedMixed.getString("compatibility"))
        assertEquals("none", typedMixed.getJSONObject("layout").getString("adaptation"))
        assertEquals(false, typedMixed.getJSONObject("draw_list").getBoolean("expand_markers"))

        for (invalid in listOf("""{"version":3}""", """{"version":4.0}""", """{"svg":[]}""", """{"draw_list":1}""")) {
            try {
                MermanSvgOptions.builder()
                    .profile(MermanSvgProfile.AUTO)
                    .drawListExpandMarkers(true)
                    .baseOptionsJson(invalid)
                    .toOptionsJson()
                throw AssertionError("Expected IllegalArgumentException for $invalid")
            } catch (_: IllegalArgumentException) {
                // Expected validation failure.
            }
        }
    }
}
