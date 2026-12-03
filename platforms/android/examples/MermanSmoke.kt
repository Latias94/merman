package io.merman.examples

import io.merman.Merman
import io.merman.MermanEngine
import io.merman.MermanEngineServices
import io.merman.MermanException
import io.merman.MermanIconPack
import io.merman.MermanIconPackSet
import io.merman.MermanOperationResult
import io.merman.MermanThemeAppearance
import io.merman.MermanThemeDocument
import io.merman.MermanThemeResolution
import io.merman.MermanThemeResolveOptions
import org.json.JSONObject

fun runMermanSmoke() {
    val iconPackSet = MermanIconPackSet.fromPacks(
        listOf(
            MermanIconPack(
                json = """
                    {
                      "icons":{
                        "rocket":{
                          "body":"<path data-icon=\"android-registry\" d=\"M0 0H16V16H0z\"/>"
                        }
                      }
                    }
                """.trimIndent(),
                registrationName = "smoke",
            ),
        ),
    )
    var measureCalls = 0
    val engine = MermanEngine(
        optionsJson = """{"resources":{"profile":"interactive"}}""",
        services = MermanEngineServices(
            iconPackSet = iconPackSet,
            textMeasurer = {
                measureCalls += 1
                null
            },
        ),
    )
    val iconSvg = engine.renderSvg(
        "flowchart TD\nA@{ icon: \"smoke:rocket\", label: \"Hello\" } --> B[World]",
    )
    check(iconSvg.contains("<svg") && iconSvg.contains("Hello") &&
        iconSvg.contains("android-registry") && measureCalls > 0) {
        "service-backed SVG smoke failed"
    }
    check(engine.renderAscii("flowchart TD\nA --> B").contains("A")) {
        "ASCII smoke failed"
    }
    check(engine.analyzeJson("flowchart TD\nA --> B").isNotEmpty()) {
        "analysis smoke failed"
    }
    val drawListSource = """
        ---
        config:
          layout: dagre
          look: classic
          htmlLabels: false
          flowchart:
            htmlLabels: false
            curve: linear
        ---
        flowchart LR
        Alpha --> Beta
    """.trimIndent()
    val drawList = JSONObject(Merman.drawListJson(drawListSource))
    check(drawList.getInt("schemaVersion") == 1 && drawList.getJSONArray("markers").length() > 0)
    val markerOptions = """{"draw_list":{"expand_markers":true}}"""
    val expandedDrawList = engine.drawListJson(drawListSource, markerOptions)
    check(expandedDrawList == Merman.drawListJson(drawListSource, markerOptions))
    check(JSONObject(expandedDrawList).getJSONArray("markers").length() == 0)
    val mathSource = "flowchart TD\nA[\"\$\$x^2\$\$\"] --> B"
    listOf(
        "one-shot" to Merman.renderSvg(mathSource),
        "reusable" to engine.renderSvg(mathSource),
    ).forEach { (consumer, svg) ->
        val factory = javax.xml.parsers.DocumentBuilderFactory.newInstance()
        factory.isNamespaceAware = true
        val document = factory.newDocumentBuilder()
            .parse(java.io.ByteArrayInputStream(svg.toByteArray(Charsets.UTF_8)))
        val viewports = document.getElementsByTagNameNS("http://www.w3.org/2000/svg", "svg")
        check(viewports.length > 1 && !svg.contains("\$\$")) {
            "$consumer did not render a formula SVG viewport"
        }
        for (index in 1 until viewports.length) {
            val viewport = viewports.item(index) as org.w3c.dom.Element
            val viewBox = viewport.getAttribute("viewBox").trim().split(Regex("[,\\s]+"))
                .map { it.toDouble() }
            val paths = viewport.getElementsByTagNameNS("http://www.w3.org/2000/svg", "path")
            check(viewBox.size == 4 && viewBox.all { it.isFinite() } &&
                viewBox[2] > 0 && viewBox[3] > 0 && (0 until paths.length).any {
                    (paths.item(it) as org.w3c.dom.Element).getAttribute("d").isNotBlank()
                }) {
                "$consumer formula lost its finite viewport or outlined glyphs"
            }
        }
    }
    MermanEngine(optionsJson = """{"resources":{"profile":"constrained"}}""").use { constrained ->
        try {
            constrained.renderSvg(mathSource)
            error("constrained engine unexpectedly admitted native math")
        } catch (error: io.merman.MermanException) {
            check(error.kind == io.merman.MermanErrorKind.MISSING_CAPABILITY &&
                error.capabilityId == "math") {
                "constrained math rejection lost its capability identity"
            }
        }
    }
    val catalog = JSONObject(Merman.themeCatalogJson())
    check(catalog.getInt("schema_version") == 2) { "unexpected theme catalog schema" }
    val presets = catalog.getJSONArray("presets")
    val studio = (0 until presets.length()).map(presets::getJSONObject)
        .single { it.getString("id") == "studio" }
    val appearances = studio.getJSONArray("appearances")
    check((0 until appearances.length()).map(appearances::getString) == listOf("light", "dark") &&
        studio.getString("default_appearance") == "light") {
        "Studio lost its declared appearances"
    }
    checkThemeV2(
        "one-shot",
        execute = { operation, source, options -> Merman.execute(operation, source, options) },
        exportThemePreset = Merman::exportThemePreset,
        resolveTheme = { document, options -> Merman.resolveTheme(document, options) },
    )
    checkThemeV2(
        "reusable",
        execute = { operation, source, options -> engine.execute(operation, source, options) },
        exportThemePreset = engine::exportThemePreset,
        resolveTheme = { document, options -> engine.resolveTheme(document, options) },
    )
    listOf(
        "png" to { engine.renderPng("flowchart TD\nA --> B") },
        "jpeg" to { engine.renderJpeg("flowchart TD\nA --> B") },
        "pdf" to { engine.renderPdf("flowchart TD\nA --> B") },
    ).forEach { (capabilityId, operation) ->
        try {
            operation()
            error("default native artifact unexpectedly supports $capabilityId")
        } catch (error: io.merman.MermanException) {
            check(
                error.kind == io.merman.MermanErrorKind.MISSING_CAPABILITY &&
                    error.capabilityId == capabilityId,
            ) {
                "$capabilityId failure lost its missing-capability contract"
            }
        }
    }
    engine.close()
}

private fun checkThemeV2(
    consumer: String,
    execute: (String, String, String?) -> MermanOperationResult,
    exportThemePreset: (String) -> MermanThemeDocument,
    resolveTheme: (MermanThemeDocument, MermanThemeResolveOptions) -> MermanThemeResolution,
) {
    val exportedDoc = exportThemePreset("studio")
    val rawExport = execute("export-theme-preset", "studio", null)
    val documentText = exportedDoc.jsonText
    val document = exportedDoc.jsonObject
    val appearances = document.getJSONObject("appearances")
    check(rawExport.mediaType == "application/json" && documentText == rawExport.utf8Text &&
        document.getInt("schema_version") == 2 &&
        document.getString("id") == "studio" && appearances.has("light") && appearances.has("dark")) {
        "$consumer did not export an editable paired preset"
    }

    val resolutions = mutableListOf<String>()
    val drawings = mutableListOf<String>()
    listOf(
        MermanThemeAppearance.LIGHT,
        MermanThemeAppearance.DARK,
        MermanThemeAppearance.LIGHT,
    ).forEachIndexed { index, appearance ->
        val input = if (index == 2) exportedDoc else MermanThemeDocument.fromJson(document)
        val resolution = resolveTheme(
            input,
            MermanThemeResolveOptions(appearance = appearance, expand = index == 0),
        )
        check(resolution is MermanThemeResolution.Success &&
            resolution.resolved.getString("appearance") == appearance.wireValue &&
            (index != 0 || resolution.expandedDocument != null)) {
            "$consumer resolved the wrong appearance: $resolution"
        }
        resolutions.add(resolution.resolved.toString())

        val options = JSONObject()
            .put("theme", JSONObject().put("document", document).put("appearance", appearance.wireValue))
            .put("site_config", JSONObject().put("htmlLabels", false).put("layout", "dagre"))
            .put("svg", JSONObject().put("diagram_id", "android-paired-theme"))
        val drawing = execute("svg", "flowchart LR\nA[Review] --> B[Publish]", options.toString())
        val outcome = drawing.metadata.jsonObject.getJSONObject("theme_outcome")
        check(outcome.getString("mode") == "merman_native" &&
            outcome.getString("appearance") == appearance.wireValue &&
            outcome.optJSONArray("notices") != null) {
            "$consumer SVG lost its theme outcome: $outcome"
        }
        drawings.add(drawing.utf8Text)
    }
    check(resolutions[0] != resolutions[1] && resolutions[0] == resolutions[2] &&
        drawings[0] != drawings[1] && drawings[0] == drawings[2]) {
        "$consumer lost paired-theme isolation"
    }

    val lowContrast = MermanThemeDocument.fromJson(
        JSONObject()
            .put("schema_version", 2)
            .put("extends", "studio")
            .put("roles", JSONObject().put("text.primary", "#FFFFFF")),
    )
    listOf(false to "low_contrast", true to "contrast_adjusted").forEach { (autoFix, expectedKind) ->
        val checked = resolveTheme(lowContrast, MermanThemeResolveOptions(autoFixContrast = autoFix))
        check(checked is MermanThemeResolution.Success &&
            (if (autoFix) checked.contrastGrade != "warning" else checked.contrastGrade == "warning") &&
            checked.contrastRows?.size == 13 &&
            (if (autoFix) checked.fixedDocument != null else checked.fixedDocument == null) &&
            checked.notices.any {
                it.optString("kind") == expectedKind && it.optString("foreground") == "text.primary"
            }) {
            "$consumer did not forward autoFixContrast=$autoFix"
        }
    }

    fun checkDocumentError(raw: String, column: Int, path: String, message: String) {
        val diagnostic = resolveTheme(
            MermanThemeDocument.fromJsonText(raw),
            MermanThemeResolveOptions(),
        )
        check(diagnostic is MermanThemeResolution.Diagnostic && diagnostic.line == 3 &&
            diagnostic.column == column && diagnostic.path == path &&
            diagnostic.message.contains(message)) {
            "$consumer lost the theme document diagnostic: $diagnostic"
        }
    }
    checkDocumentError("{\n  \"schema_version\": 2,\n  \"extends\": ]\n}", 14, "extends", "expected value")
    checkDocumentError("{\n  \"schema_version\": 2,\n  \"schema_version\": 2\n}", 18, ".", "duplicate key")

    try {
        execute("resolve-theme", "{}", null)
        error("$consumer accepted a resolve-theme request without a document")
    } catch (error: MermanException) {
        check(error.codeName == "MERMAN_INVALID_ARGUMENT") {
            "$consumer lost the invalid request error identity"
        }
    }
}
