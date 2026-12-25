package io.merman

import java.util.concurrent.atomic.AtomicLong

/**
 * Reusable Android engine with immutable constructor-owned services.
 *
 * Calls may run concurrently when [services] has no host callback. A callback-backed engine
 * serializes operation admission and rejects competing or re-entrant calls with typed failures.
 * [close] is idempotent; a busy or re-entrant failure leaves the complete engine intact for retry.
 */
class MermanEngine @JvmOverloads constructor(
    optionsJson: String? = null,
    services: MermanEngineServices? = null,
) : AutoCloseable {
    private val handle = AtomicLong()
    private var textMeasurer = services?.textMeasurer

    init {
        val iconPackSet = services?.iconPackSet
        handle.set(if (iconPackSet == null) {
            nativeNew(optionsJson, emptyArray(), emptyArray(), textMeasurer)
        } else {
            iconPackSet.withBorrowedPacks { packJson, registrationNames ->
                nativeNew(optionsJson, packJson, registrationNames, textMeasurer)
            }
        })
    }

    /** Executes any operation ID advertised by [Merman.runtimeCatalogJson]. */
    @JvmOverloads
    fun execute(
        operationId: String,
        source: String,
        optionsJson: String? = null,
        uri: String? = null,
    ): MermanOperationResult = withLiveHandle {
        nativeExecute(it, operationId, source, optionsJson, uri)
    }

    /** Executes an operation with caller-owned cooperative cancellation or a relative deadline. */
    fun execute(
        operationId: String,
        source: String,
        control: MermanOperationControl,
        optionsJson: String? = null,
        uri: String? = null,
    ): MermanOperationResult = withLiveHandle { current ->
        control.withToken { token ->
            nativeExecuteControlled(current, operationId, source, optionsJson, uri, token)
        }
    }

    /** Java-friendly overloads for controlled execution without conflicting with [execute]. */
    @JvmOverloads
    fun executeControlled(
        operationId: String,
        source: String,
        control: MermanOperationControl,
        optionsJson: String? = null,
        uri: String? = null,
    ): MermanOperationResult = execute(operationId, source, control, optionsJson, uri)

    @JvmOverloads
    fun renderSvg(source: String, optionsJson: String? = null): String =
        executeText(MermanBindingOperationId.SVG, source, optionsJson)

    @JvmOverloads
    fun renderAscii(source: String, optionsJson: String? = null): String =
        executeText(MermanBindingOperationId.ASCII, source, optionsJson)

    @JvmOverloads
    fun renderAsciiResult(source: String, optionsJson: String? = null): MermanOperationResult =
        execute(MermanBindingOperationId.ASCII, source, optionsJson)

    @JvmOverloads
    fun renderPng(source: String, optionsJson: String? = null): ByteArray =
        renderPngResult(source, optionsJson).data

    @JvmOverloads
    fun renderPngResult(source: String, optionsJson: String? = null): MermanOperationResult =
        execute(MermanBindingOperationId.PNG, source, optionsJson)

    @JvmOverloads
    fun renderJpeg(source: String, optionsJson: String? = null): ByteArray =
        renderJpegResult(source, optionsJson).data

    @JvmOverloads
    fun renderJpegResult(source: String, optionsJson: String? = null): MermanOperationResult =
        execute(MermanBindingOperationId.JPEG, source, optionsJson)

    @JvmOverloads
    fun renderPdf(source: String, optionsJson: String? = null): ByteArray =
        renderPdfResult(source, optionsJson).data

    @JvmOverloads
    fun renderPdfResult(source: String, optionsJson: String? = null): MermanOperationResult =
        execute(MermanBindingOperationId.PDF, source, optionsJson)

    @JvmOverloads
    fun parseJson(source: String, optionsJson: String? = null): String =
        executeText(MermanBindingOperationId.SEMANTIC_JSON, source, optionsJson)

    @JvmOverloads
    fun layoutJson(source: String, optionsJson: String? = null): String =
        executeText(MermanBindingOperationId.LAYOUT_JSON, source, optionsJson)

    @JvmOverloads
    fun drawListJson(source: String, optionsJson: String? = null): String =
        executeText(MermanBindingOperationId.DRAW_LIST_JSON, source, optionsJson)

    @JvmOverloads
    fun drawListBinary(source: String, optionsJson: String? = null): ByteArray =
        drawListBinaryResult(source, optionsJson).data

    @JvmOverloads
    fun drawListBinaryResult(source: String, optionsJson: String? = null): MermanOperationResult =
        execute(MermanBindingOperationId.DRAW_LIST_BIN, source, optionsJson)

    @JvmOverloads
    fun analyzeJson(source: String, optionsJson: String? = null): String =
        executeText(MermanBindingOperationId.ANALYSIS_JSON, source, optionsJson)

    @JvmOverloads
    fun analysisFactsJson(source: String, optionsJson: String? = null): String =
        executeText(MermanBindingOperationId.ANALYSIS_FACTS_JSON, source, optionsJson)

    @JvmOverloads
    fun analyzeDocumentJson(source: String, uri: String, optionsJson: String? = null): String =
        executeText(MermanBindingOperationId.DOCUMENT_ANALYSIS_JSON, source, optionsJson, uri)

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

    @JvmOverloads
    fun validateJson(source: String, optionsJson: String? = null): String =
        executeText(MermanBindingOperationId.VALIDATION_JSON, source, optionsJson)

    @JvmOverloads
    fun svgPlanJson(source: String, optionsJson: String? = null): String =
        executeText(MermanBindingOperationId.SVG_PLAN_JSON, source, optionsJson)

    /** Exports a built-in Theme v2 preset as an editable document carrying all of its appearances. */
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

    override fun close() {
        val current = handle.get()
        if (current != 0L && nativeTryClose(current) && handle.compareAndSet(current, 0L)) {
            textMeasurer = null
        }
    }

    @Suppress("unused")
    protected fun finalize() {
        synchronized(this) {
            val current = handle.getAndSet(0L)
            if (current != 0L) {
                nativeTryClose(current)
            }
        }
    }

    private fun executeText(
        operationId: String,
        source: String,
        optionsJson: String? = null,
        uri: String? = null,
    ): String = execute(operationId, source, optionsJson, uri).utf8Text

    /** The finalizer's monitor keeps this engine and its callback reachable through JNI calls on API 23+. */
    private inline fun <T> withLiveHandle(call: (Long) -> T): T {
        val current = handle.get()
        if (current == 0L) {
            throw MermanException.invalidArgument("Merman engine is closed")
        }
        try {
            return call(current)
        } finally {
            synchronized(this) {}
        }
    }

    private companion object {
        init {
            Merman.ensureNativeReady()
        }

        @JvmStatic
        private external fun nativeNew(
            optionsJson: String?,
            iconPackJson: Array<String>,
            iconPackRegistrationNames: Array<String?>,
            textMeasurer: MermanTextMeasurer?,
        ): Long

        @JvmStatic
        private external fun nativeTryClose(handle: Long): Boolean

        @JvmStatic
        private external fun nativeExecute(
            handle: Long,
            operationId: String,
            source: String,
            optionsJson: String?,
            uri: String?,
        ): MermanOperationResult

        @JvmStatic
        private external fun nativeExecuteControlled(
            handle: Long,
            operationId: String,
            source: String,
            optionsJson: String?,
            uri: String?,
            controlToken: Long,
        ): MermanOperationResult
    }
}
