package io.merman

import org.json.JSONArray
import org.json.JSONObject
import org.json.JSONTokener

/** Supported appearance variants for native Theme v2 documents and presets. */
enum class MermanThemeAppearance(val wireValue: String) {
    LIGHT("light"),
    DARK("dark"),
    ;

    companion object {
        @JvmStatic
        fun fromWireValue(value: String): MermanThemeAppearance = when (value) {
            LIGHT.wireValue -> LIGHT
            DARK.wireValue -> DARK
            else -> throw IllegalArgumentException("Unsupported Theme v2 appearance: $value")
        }
    }
}

/**
 * An editable Theme v2 document carried as JSON text.
 *
 * Keeping the exact source text lets `resolveTheme` return document-relative `line`, `column`,
 * and `path` diagnostics even for malformed JSON or duplicate keys.
 */
class MermanThemeDocument private constructor(val jsonText: String) {
    /** Decodes a fresh, editable [JSONObject] without modifying [jsonText]. */
    val jsonObject: JSONObject
        get() = parseStrictJsonObject(jsonText, "theme document")

    override fun equals(other: Any?): Boolean =
        this === other || (other is MermanThemeDocument && jsonText == other.jsonText)

    override fun hashCode(): Int = jsonText.hashCode()

    override fun toString(): String = "MermanThemeDocument(length=${jsonText.length})"

    companion object {
        /** Keeps the original text without parsing it, even if it is not valid JSON. */
        @JvmStatic
        fun fromJsonText(jsonText: String): MermanThemeDocument = MermanThemeDocument(jsonText)

        /** Snapshots an edited JSON object as document text. */
        @JvmStatic
        fun fromJson(json: JSONObject): MermanThemeDocument = MermanThemeDocument(json.toString())
    }
}

/** Request options for compiling a Theme v2 document through `resolveTheme`. */
data class MermanThemeResolveOptions @JvmOverloads constructor(
    val appearance: MermanThemeAppearance? = null,
    val autoFixContrast: Boolean = false,
    val expand: Boolean = false,
)

/**
 * The native result of compiling a Theme v2 document.
 *
 * Document diagnostics are returned as [Diagnostic] values. Operation failures still throw
 * [MermanException].
 */
sealed class MermanThemeResolution {
    /** Complete native response JSON, including additive fields unknown to this SDK version. */
    abstract val rawJson: String

    /** Returns a fresh, editable copy of the complete native response object. */
    val jsonObject: JSONObject
        get() = JSONObject(rawJson)

    /** Resolved Theme v2 settings and compiler notices for a valid document. */
    class Success internal constructor(
        override val rawJson: String,
        val contrastGrade: String?,
        val expandedDocument: MermanThemeDocument?,
        val fixedDocument: MermanThemeDocument?,
    ) : MermanThemeResolution() {
        /** Returns a fresh copy of the resolved Theme v2 settings object. */
        val resolved: JSONObject
            get() = JSONObject(rawJson).getJSONObject("resolved")

        /** Returns a fresh list of compiler contrast and adjustment notice objects. */
        val notices: List<JSONObject>
            get() {
                val array = JSONObject(rawJson).getJSONArray("notices")
                return List(array.length()) { index -> array.getJSONObject(index) }
            }

        /** Returns a fresh list of compiler contrast rows, when present in the native response. */
        val contrastRows: List<JSONObject>?
            get() {
                val root = JSONObject(rawJson)
                if (!root.has("contrast_rows") || root.isNull("contrast_rows")) {
                    return null
                }
                val array = root.getJSONArray("contrast_rows")
                return List(array.length()) { index -> array.getJSONObject(index) }
            }

        override fun equals(other: Any?): Boolean =
            this === other || (other is Success && rawJson == other.rawJson)

        override fun hashCode(): Int = rawJson.hashCode()

        override fun toString(): String =
            "MermanThemeResolution.Success(contrastGrade=$contrastGrade)"
    }

    /** A compiler diagnostic for an invalid Theme v2 document, with any source location. */
    class Diagnostic internal constructor(
        override val rawJson: String,
        val message: String,
        val path: String?,
        val line: Int?,
        val column: Int?,
    ) : MermanThemeResolution() {
        override fun equals(other: Any?): Boolean =
            this === other || (
                other is Diagnostic &&
                    rawJson == other.rawJson &&
                    message == other.message &&
                    path == other.path &&
                    line == other.line &&
                    column == other.column
                )

        override fun hashCode(): Int = rawJson.hashCode()

        override fun toString(): String =
            "MermanThemeResolution.Diagnostic(message=$message, path=$path, line=$line, column=$column)"
    }

    companion object {
        /** Validates and decodes the native `resolve-theme` JSON response text. */
        @JvmStatic
        fun fromJsonText(jsonText: String): MermanThemeResolution =
            fromJson(parseStrictJsonObject(jsonText, "theme resolution response"))

        /** Validates and snapshots a decoded native `resolve-theme` JSON object. */
        @JvmStatic
        fun fromJson(json: JSONObject): MermanThemeResolution {
            val rawJson = json.toString()
            val snapshot = JSONObject(rawJson)
            val ok = snapshot.opt("ok") as? Boolean
                ?: throw MermanException("Invalid theme resolution response: `ok` must be a boolean")
            return if (ok) {
                val resolved = snapshot.opt("resolved")
                if (resolved !is JSONObject) {
                    throw MermanException(
                        "Invalid theme resolution response: `resolved` must be a JSON object",
                    )
                }
                val notices = snapshot.opt("notices")
                if (notices !is JSONArray) {
                    throw MermanException(
                        "Invalid theme resolution response: `notices` must be a JSON array",
                    )
                }
                for (index in 0 until notices.length()) {
                    if (notices.opt(index) !is JSONObject) {
                        throw MermanException(
                            "Invalid theme resolution response: notice at index $index must be a JSON object",
                        )
                    }
                }
                val contrastGrade = optionalStringField(snapshot, "contrast_grade")
                if (snapshot.has("contrast_rows") && !snapshot.isNull("contrast_rows")) {
                    val rows = snapshot.opt("contrast_rows")
                    if (rows !is JSONArray) {
                        throw MermanException(
                            "Invalid theme resolution response: `contrast_rows` must be a JSON array or null",
                        )
                    }
                    for (index in 0 until rows.length()) {
                        if (rows.opt(index) !is JSONObject) {
                            throw MermanException(
                                "Invalid theme resolution response: contrast row at index $index must be a JSON object",
                            )
                        }
                    }
                }
                val expandedDocument = optionalDocumentField(snapshot, "expanded_document")
                val fixedDocument = optionalDocumentField(snapshot, "fixed_document")
                Success(
                    rawJson = rawJson,
                    contrastGrade = contrastGrade,
                    expandedDocument = expandedDocument,
                    fixedDocument = fixedDocument,
                )
            } else {
                val message = snapshot.opt("message") as? String
                    ?: throw MermanException(
                        "Invalid theme resolution response: diagnostic `message` must be a string",
                    )
                val path = optionalStringField(snapshot, "path")
                val line = optionalIntField(snapshot, "line")
                val column = optionalIntField(snapshot, "column")
                Diagnostic(
                    rawJson = rawJson,
                    message = message,
                    path = path,
                    line = line,
                    column = column,
                )
            }
        }
    }
}

internal fun buildResolveThemeRequestJson(
    document: MermanThemeDocument,
    options: MermanThemeResolveOptions,
): String {
    val payload = JSONObject().put("document", document.jsonText)
    options.appearance?.let { payload.put("appearance", it.wireValue) }
    if (options.autoFixContrast) {
        payload.put("auto_fix_contrast", true)
    }
    if (options.expand) {
        payload.put("expand", true)
    }
    return payload.toString()
}

internal fun exportThemePresetWith(
    presetId: String,
    execute: (operationId: String, source: String) -> MermanOperationResult,
): MermanThemeDocument {
    val result = execute(MermanBindingOperationId.EXPORT_THEME_PRESET, presetId)
    return MermanThemeDocument.fromJsonText(result.utf8Text)
}

internal fun resolveThemeWith(
    document: MermanThemeDocument,
    options: MermanThemeResolveOptions,
    execute: (operationId: String, source: String) -> MermanOperationResult,
): MermanThemeResolution {
    val requestJson = buildResolveThemeRequestJson(document, options)
    val result = execute(MermanBindingOperationId.RESOLVE_THEME, requestJson)
    return MermanThemeResolution.fromJsonText(result.utf8Text)
}

private fun parseStrictJsonObject(jsonText: String, label: String): JSONObject {
    val tokener = JSONTokener(jsonText)
    val value = try {
        tokener.nextValue()
    } catch (error: Exception) {
        throw MermanException("Invalid $label: ${error.message}")
    }
    if (value !is JSONObject) {
        throw MermanException("Invalid $label: expected a JSON object")
    }
    val trailing = try {
        tokener.nextClean()
    } catch (error: Exception) {
        throw MermanException("Invalid $label: ${error.message}")
    }
    if (trailing != 0.toChar()) {
        throw MermanException("Invalid $label: unexpected trailing content")
    }
    return value
}

private fun optionalStringField(json: JSONObject, key: String): String? {
    val raw = json.opt(key)
    if (raw == null || raw === JSONObject.NULL) {
        return null
    }
    return raw as? String ?: throw MermanException(
        "Invalid theme resolution response: `$key` must be a string or null",
    )
}

private fun optionalIntField(json: JSONObject, key: String): Int? {
    val raw = json.opt(key)
    if (raw == null || raw === JSONObject.NULL) {
        return null
    }
    return when (raw) {
        is Int -> raw
        is Long -> raw.takeIf { it in Int.MIN_VALUE..Int.MAX_VALUE }?.toInt()
            ?: throw MermanException("Invalid theme resolution response: `$key` exceeds Int range")
        is Number -> {
            val doubleValue = raw.toDouble()
            if (!doubleValue.isFinite() || doubleValue % 1.0 != 0.0) {
                throw MermanException(
                    "Invalid theme resolution response: `$key` must be an integer or null",
                )
            }
            val longValue = raw.toLong()
            if (longValue < Int.MIN_VALUE || longValue > Int.MAX_VALUE) {
                throw MermanException("Invalid theme resolution response: `$key` exceeds Int range")
            }
            longValue.toInt()
        }
        else -> throw MermanException(
            "Invalid theme resolution response: `$key` must be an integer or null",
        )
    }
}

private fun optionalDocumentField(json: JSONObject, key: String): MermanThemeDocument? {
    val raw = json.opt(key)
    if (raw == null || raw === JSONObject.NULL) {
        return null
    }
    val obj = raw as? JSONObject ?: throw MermanException(
        "Invalid theme resolution response: `$key` must be a JSON object or null",
    )
    return MermanThemeDocument.fromJson(obj)
}
