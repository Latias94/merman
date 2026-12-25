package io.merman

import org.json.JSONObject

/**
 * Stateless Android entry point for discovery and one-shot operations.
 *
 * Native methods are registered during `JNI_OnLoad`; no Java-name-derived JNI symbols are part of
 * the public native library contract. The package validates the runtime catalog before use so the
 * Kotlin and native slices must come from the same AAR.
 */
object Merman {
    const val TRANSPORT_API_VERSION: Int = ANDROID_TRANSPORT_API_VERSION

    private val runtimeCatalogJsonCache: String by lazy(LazyThreadSafetyMode.SYNCHRONIZED) {
        validateRuntimeCatalogPayload(nativeRuntimeCatalogJson())
    }

    init {
        System.loadLibrary("merman_android_jni")
        runtimeCatalogJsonCache
    }

    @JvmStatic
    internal fun ensureNativeReady() = Unit

    val packageVersion: String
        get() = JSONObject(runtimeCatalogJson()).getString("package_version")

    private val supportedDiagramsJsonCache: String by lazy(LazyThreadSafetyMode.PUBLICATION) {
        metadataJson(MermanBindingMetadataId.SUPPORTED_DIAGRAMS)
    }

    private val asciiCapabilitiesJsonCache: String by lazy(LazyThreadSafetyMode.PUBLICATION) {
        metadataJson(MermanBindingMetadataId.ASCII_CAPABILITIES)
    }

    private val diagramFamilyCapabilitiesJsonCache: String by lazy(LazyThreadSafetyMode.PUBLICATION) {
        metadataJson(MermanBindingMetadataId.DIAGRAM_FAMILY_CAPABILITIES)
    }

    private val lintRuleCatalogJsonCache: String by lazy(LazyThreadSafetyMode.PUBLICATION) {
        metadataJson(MermanBindingMetadataId.LINT_RULE_CATALOG)
    }

    private val supportedThemesJsonCache: String by lazy(LazyThreadSafetyMode.PUBLICATION) {
        metadataJson(MermanBindingMetadataId.SUPPORTED_THEMES)
    }

    private val themeCatalogJsonCache: String by lazy(LazyThreadSafetyMode.PUBLICATION) {
        metadataJson(MermanBindingMetadataId.THEME_CATALOG)
    }

    /** Executes any operation ID exposed by [runtimeCatalogJson]. */
    @JvmStatic
    @JvmOverloads
    fun execute(
        operationId: String,
        source: String,
        optionsJson: String? = null,
        uri: String? = null,
    ): MermanOperationResult = nativeExecute(operationId, source, optionsJson, uri)

    /** Executes an operation with caller-owned cooperative cancellation or a relative deadline. */
    @JvmStatic
    fun execute(
        operationId: String,
        source: String,
        control: MermanOperationControl,
        optionsJson: String? = null,
        uri: String? = null,
    ): MermanOperationResult = control.withToken { token ->
        nativeExecuteControlled(operationId, source, optionsJson, uri, token)
    }

    /** Java-friendly overloads for controlled execution without conflicting with [execute]. */
    @JvmStatic
    @JvmOverloads
    fun executeControlled(
        operationId: String,
        source: String,
        control: MermanOperationControl,
        optionsJson: String? = null,
        uri: String? = null,
    ): MermanOperationResult = execute(operationId, source, control, optionsJson, uri)

    @JvmStatic
    @JvmOverloads
    fun renderSvg(source: String, optionsJson: String? = null): String =
        executeText(MermanBindingOperationId.SVG, source, optionsJson)

    @JvmStatic
    @JvmOverloads
    fun renderAscii(source: String, optionsJson: String? = null): String =
        executeText(MermanBindingOperationId.ASCII, source, optionsJson)

    @JvmStatic
    @JvmOverloads
    fun renderAsciiResult(source: String, optionsJson: String? = null): MermanOperationResult =
        execute(MermanBindingOperationId.ASCII, source, optionsJson)

    @JvmStatic
    @JvmOverloads
    fun renderPng(source: String, optionsJson: String? = null): ByteArray =
        renderPngResult(source, optionsJson).data

    @JvmStatic
    @JvmOverloads
    fun renderPngResult(source: String, optionsJson: String? = null): MermanOperationResult =
        execute(MermanBindingOperationId.PNG, source, optionsJson)

    @JvmStatic
    @JvmOverloads
    fun renderJpeg(source: String, optionsJson: String? = null): ByteArray =
        renderJpegResult(source, optionsJson).data

    @JvmStatic
    @JvmOverloads
    fun renderJpegResult(source: String, optionsJson: String? = null): MermanOperationResult =
        execute(MermanBindingOperationId.JPEG, source, optionsJson)

    @JvmStatic
    @JvmOverloads
    fun renderPdf(source: String, optionsJson: String? = null): ByteArray =
        renderPdfResult(source, optionsJson).data

    @JvmStatic
    @JvmOverloads
    fun renderPdfResult(source: String, optionsJson: String? = null): MermanOperationResult =
        execute(MermanBindingOperationId.PDF, source, optionsJson)

    @JvmStatic
    @JvmOverloads
    fun parseJson(source: String, optionsJson: String? = null): String =
        executeText(MermanBindingOperationId.SEMANTIC_JSON, source, optionsJson)

    @JvmStatic
    @JvmOverloads
    fun layoutJson(source: String, optionsJson: String? = null): String =
        executeText(MermanBindingOperationId.LAYOUT_JSON, source, optionsJson)

    @JvmStatic
    @JvmOverloads
    fun drawListJson(source: String, optionsJson: String? = null): String =
        executeText(MermanBindingOperationId.DRAW_LIST_JSON, source, optionsJson)

    @JvmStatic
    @JvmOverloads
    fun drawListBinary(source: String, optionsJson: String? = null): ByteArray =
        drawListBinaryResult(source, optionsJson).data

    @JvmStatic
    @JvmOverloads
    fun drawListBinaryResult(source: String, optionsJson: String? = null): MermanOperationResult =
        execute(MermanBindingOperationId.DRAW_LIST_BIN, source, optionsJson)

    @JvmStatic
    @JvmOverloads
    fun analyzeJson(source: String, optionsJson: String? = null): String =
        executeText(MermanBindingOperationId.ANALYSIS_JSON, source, optionsJson)

    @JvmStatic
    @JvmOverloads
    fun analysisFactsJson(source: String, optionsJson: String? = null): String =
        executeText(MermanBindingOperationId.ANALYSIS_FACTS_JSON, source, optionsJson)

    @JvmStatic
    @JvmOverloads
    fun analyzeDocumentJson(source: String, uri: String, optionsJson: String? = null): String =
        executeText(MermanBindingOperationId.DOCUMENT_ANALYSIS_JSON, source, optionsJson, uri)

    @JvmStatic
    @JvmOverloads
    fun analyzeDocumentFactsJson(
        source: String,
        uri: String,
        optionsJson: String? = null,
    ): String = executeText(
        MermanBindingOperationId.DOCUMENT_ANALYSIS_FACTS_JSON,
        source,
        optionsJson,
        uri,
    )

    @JvmStatic
    @JvmOverloads
    fun validateJson(source: String, optionsJson: String? = null): String =
        executeText(MermanBindingOperationId.VALIDATION_JSON, source, optionsJson)

    @JvmStatic
    @JvmOverloads
    fun svgPlanJson(source: String, optionsJson: String? = null): String =
        executeText(MermanBindingOperationId.SVG_PLAN_JSON, source, optionsJson)

    @JvmStatic
    fun supportedDiagramsJson(): String = supportedDiagramsJsonCache

    /** Returns the capability, registry, resource, and constructor-service facts for this AAR. */
    @JvmStatic
    fun runtimeCatalogJson(): String = runtimeCatalogJsonCache

    /** Returns any metadata collection ID advertised by [runtimeCatalogJson]. */
    @JvmStatic
    fun metadataJson(id: String): String = nativeMetadataJson(id)

    @JvmStatic
    fun asciiCapabilitiesJson(): String = asciiCapabilitiesJsonCache

    @JvmStatic
    fun diagramFamilyCapabilitiesJson(): String = diagramFamilyCapabilitiesJsonCache

    @JvmStatic
    fun lintRuleCatalogJson(): String = lintRuleCatalogJsonCache

    @JvmStatic
    fun supportedThemesJson(): String = supportedThemesJsonCache

    @JvmStatic
    fun themeCatalogJson(): String = themeCatalogJsonCache

    /** Exports a built-in Theme v2 preset as an editable document carrying all of its appearances. */
    @JvmStatic
    @JvmOverloads
    fun exportThemePreset(
        presetId: String,
        control: MermanOperationControl? = null,
    ): MermanThemeDocument = exportThemePresetWith(presetId) { operationId, source ->
        if (control == null) {
            execute(operationId, source)
        } else {
            execute(operationId, source, control)
        }
    }

    /** Resolves and validates a Theme v2 document using labeled authoring options. */
    @JvmStatic
    @JvmOverloads
    fun resolveTheme(
        document: MermanThemeDocument,
        appearance: MermanThemeAppearance? = null,
        autoFixContrast: Boolean = false,
        expand: Boolean = false,
        control: MermanOperationControl? = null,
    ): MermanThemeResolution = resolveTheme(
        document,
        MermanThemeResolveOptions(
            appearance = appearance,
            autoFixContrast = autoFixContrast,
            expand = expand,
        ),
        control,
    )

    /** Resolves and validates a Theme v2 document using a typed options value. */
    @JvmStatic
    @JvmOverloads
    fun resolveTheme(
        document: MermanThemeDocument,
        options: MermanThemeResolveOptions,
        control: MermanOperationControl? = null,
    ): MermanThemeResolution = resolveThemeWith(document, options) { operationId, source ->
        if (control == null) {
            execute(operationId, source)
        } else {
            execute(operationId, source, control)
        }
    }

    private fun executeText(
        operationId: String,
        source: String,
        optionsJson: String? = null,
        uri: String? = null,
    ): String = execute(operationId, source, optionsJson, uri).utf8Text

    internal fun validateRuntimeCatalogPayload(json: String): String =
        MermanRuntimeCatalogValidator.validate(json)

    @JvmStatic
    private external fun nativeRuntimeCatalogJson(): String

    @JvmStatic
    private external fun nativeExecute(
        operationId: String,
        source: String,
        optionsJson: String?,
        uri: String?,
    ): MermanOperationResult

    @JvmStatic
    private external fun nativeExecuteControlled(
        operationId: String,
        source: String,
        optionsJson: String?,
        uri: String?,
        controlToken: Long,
    ): MermanOperationResult

    @JvmStatic
    private external fun nativeMetadataJson(id: String): String
}
