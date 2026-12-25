package io.merman

import org.json.JSONObject

/** SVG producer selection for an Options JSON request. */
public enum class MermanSvgProfile(public val wireValue: String) {
    PARITY("parity"),
    COMPACT("compact"),
    AUTO("auto"),
}

/** Default layout backend for a request. Source configuration can override it. */
public enum class MermanLayoutBackend(public val wireValue: String) {
    DAGRE("dagre"),
    ELK("elk"),
    CYTOSCAPE("cose-bilkent"),
    SHOAL("shoal"),
    GRID("grid"),
    LAYERED("layered"),
}

/** Input semantic compatibility policy for an Options JSON request. */
public enum class MermanCompatibility(public val wireValue: String) {
    MERMAID_12("mermaid-12"),
    MERMAID_13("mermaid-13"),
}

/** Request-local SVG, DrawList, theme, and layout options for `renderSvg` and related methods. */
public data class MermanSvgOptions(
    public val profile: MermanSvgProfile? = null,
    public val layoutBackend: MermanLayoutBackend? = null,
) {
    /** Encodes Options JSON v4, omitting unset groups so engine defaults apply. */
    public fun toOptionsJson(): String = encode(null, null, null, null, null, null, null)

    /** Encodes Options JSON v4 by merging configured fields onto `baseOptionsJson`. */
    public fun toOptionsJson(baseOptionsJson: String): String =
        encode(null, null, null, null, null, null, baseOptionsJson)

    internal fun encode(
        preferShoal: Boolean?,
        compatibility: String?,
        drawListExpandMarkers: Boolean?,
        theme: String?,
        background: String?,
        fitWidth: Boolean?,
        baseOptionsJson: String?,
    ): String {
        val options = parseBaseOptions(baseOptionsJson)
        profile?.let { getOrCreateObject(options, "svg").put("profile", it.wireValue) }
        if (layoutBackend != null || preferShoal != null || fitWidth != null) {
            val layout = getOrCreateObject(options, "layout")
            layoutBackend?.let { layout.put("backend", it.wireValue) }
            preferShoal?.let { layout.put("prefer_shoal", it) }
            fitWidth?.let { layout.put("adaptation", if (it) "fit-width" else "none") }
        }
        drawListExpandMarkers?.let {
            getOrCreateObject(options, "draw_list").put("expand_markers", it)
        }
        compatibility?.let { options.put("compatibility", it) }
        theme?.let { options.put("theme", it) }
        background?.let { options.put("background", it) }
        return options.toString()
    }

    /** Separate value type preserves the original constructor, equality and copy methods. */
    public data class Request(
        public val options: MermanSvgOptions,
        public val preferShoal: Boolean?,
        public val compatibility: String?,
    ) {
        public var drawListExpandMarkers: Boolean? = null
            private set
        public var theme: String? = null
            private set
        public var background: String? = null
            private set
        public var fitWidth: Boolean? = null
            private set
        public var baseOptionsJson: String? = null
            private set

        public constructor(
            options: MermanSvgOptions,
            preferShoal: Boolean?,
            compatibility: MermanCompatibility?,
            drawListExpandMarkers: Boolean?,
            theme: String?,
            background: String?,
            fitWidth: Boolean?,
            baseOptionsJson: String?,
        ) : this(options, preferShoal, compatibility?.wireValue) {
            this.drawListExpandMarkers = drawListExpandMarkers
            this.theme = theme
            this.background = background
            this.fitWidth = fitWidth
            this.baseOptionsJson = baseOptionsJson
        }

        internal fun withExtras(
            drawListExpandMarkers: Boolean?,
            theme: String?,
            background: String?,
            fitWidth: Boolean?,
            baseOptionsJson: String?,
        ): Request = Request(options, preferShoal, compatibility).also { copy ->
            copy.drawListExpandMarkers = drawListExpandMarkers
            copy.theme = theme
            copy.background = background
            copy.fitWidth = fitWidth
            copy.baseOptionsJson = baseOptionsJson
        }

        public fun withCompatibility(compatibility: MermanCompatibility?): Request =
            Request(options, preferShoal, compatibility?.wireValue).also { copy ->
                copy.drawListExpandMarkers = drawListExpandMarkers
                copy.theme = theme
                copy.background = background
                copy.fitWidth = fitWidth
                copy.baseOptionsJson = baseOptionsJson
            }

        public fun withDrawListExpandMarkers(expandMarkers: Boolean?): Request =
            withExtras(expandMarkers, theme, background, fitWidth, baseOptionsJson)

        public fun withTheme(theme: String?): Request =
            withExtras(drawListExpandMarkers, theme, background, fitWidth, baseOptionsJson)

        public fun withBackground(background: String?): Request =
            withExtras(drawListExpandMarkers, theme, background, fitWidth, baseOptionsJson)

        public fun withFitWidth(fitWidth: Boolean?): Request =
            withExtras(drawListExpandMarkers, theme, background, fitWidth, baseOptionsJson)

        public fun withBaseOptionsJson(baseOptionsJson: String?): Request =
            withExtras(drawListExpandMarkers, theme, background, fitWidth, baseOptionsJson)

        public fun toOptionsJson(): String = options.encode(
            preferShoal,
            compatibility,
            drawListExpandMarkers,
            theme,
            background,
            fitWidth,
            baseOptionsJson,
        )

        public fun toOptionsJson(baseOptionsJson: String): String = options.encode(
            preferShoal,
            compatibility,
            drawListExpandMarkers,
            theme,
            background,
            fitWidth,
            baseOptionsJson,
        )
    }

    /** Additive builder preserving `MermanSvgOptions` and `Request` primary constructor ABI. */
    public class Builder {
        public var profile: MermanSvgProfile? = null
        public var layoutBackend: MermanLayoutBackend? = null
        public var preferShoal: Boolean? = null
        public var compatibility: MermanCompatibility? = null
        public var compatibilityRaw: String? = null
        public var drawListExpandMarkers: Boolean? = null
        public var theme: String? = null
        public var background: String? = null
        public var fitWidth: Boolean? = null
        public var baseOptionsJson: String? = null

        public fun profile(value: MermanSvgProfile?): Builder = apply { profile = value }
        public fun layoutBackend(value: MermanLayoutBackend?): Builder = apply { layoutBackend = value }
        public fun preferShoal(value: Boolean?): Builder = apply { preferShoal = value }
        public fun compatibility(value: MermanCompatibility?): Builder = apply {
            compatibility = value
            compatibilityRaw = null
        }
        public fun compatibility(value: String?): Builder = apply {
            compatibilityRaw = value
            compatibility = null
        }
        public fun drawListExpandMarkers(value: Boolean?): Builder = apply { drawListExpandMarkers = value }
        public fun theme(value: String?): Builder = apply { theme = value }
        public fun background(value: String?): Builder = apply { background = value }
        public fun fitWidth(value: Boolean?): Builder = apply { fitWidth = value }
        public fun baseOptionsJson(value: String?): Builder = apply { baseOptionsJson = value }

        public fun build(): Request = Request(
            MermanSvgOptions(profile, layoutBackend),
            preferShoal,
            compatibility?.wireValue ?: compatibilityRaw,
        ).withExtras(
            drawListExpandMarkers,
            theme,
            background,
            fitWidth,
            baseOptionsJson,
        )

        public fun toOptionsJson(): String = build().toOptionsJson()
    }

    public companion object {
        public fun mixedFamily(preferShoal: Boolean? = null, compatibility: String? = null): Request =
            configured(profile = MermanSvgProfile.AUTO, preferShoal = preferShoal, compatibility = compatibility)

        public fun mixedFamily(preferShoal: Boolean? = null, compatibility: MermanCompatibility): Request =
            configured(profile = MermanSvgProfile.AUTO, preferShoal = preferShoal, compatibility = compatibility.wireValue)

        public fun configured(
            profile: MermanSvgProfile? = null,
            layoutBackend: MermanLayoutBackend? = null,
            preferShoal: Boolean? = null,
            compatibility: String? = null,
        ): Request = Request(MermanSvgOptions(profile, layoutBackend), preferShoal, compatibility)

        public fun configured(
            profile: MermanSvgProfile? = null,
            layoutBackend: MermanLayoutBackend? = null,
            preferShoal: Boolean? = null,
            compatibility: MermanCompatibility,
        ): Request = Request(MermanSvgOptions(profile, layoutBackend), preferShoal, compatibility.wireValue)

        public fun builder(): Builder = Builder()

        public fun build(block: Builder.() -> Unit): Request = Builder().apply(block).build()

        private fun parseBaseOptions(baseOptionsJson: String?): JSONObject {
            if (baseOptionsJson == null) {
                return JSONObject().put("version", MERMAN_BINDING_OPTIONS_SCHEMA_VERSION)
            }
            val options = JSONObject(baseOptionsJson)
            if (options.has("version")) {
                val rawVersion = options.get("version")
                if (rawVersion !is Int || rawVersion != MERMAN_BINDING_OPTIONS_SCHEMA_VERSION) {
                    throw IllegalArgumentException(
                        "baseOptionsJson must use Options JSON v$MERMAN_BINDING_OPTIONS_SCHEMA_VERSION",
                    )
                }
            } else {
                options.put("version", MERMAN_BINDING_OPTIONS_SCHEMA_VERSION)
            }
            return options
        }

        private fun getOrCreateObject(root: JSONObject, key: String): JSONObject {
            if (!root.has(key) || root.isNull(key)) {
                val created = JSONObject()
                root.put(key, created)
                return created
            }
            val existing = root.get(key)
            if (existing !is JSONObject) {
                throw IllegalArgumentException("baseOptionsJson $key must be a JSON object")
            }
            return existing
        }
    }
}
