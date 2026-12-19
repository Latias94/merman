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

/** Request-local SVG and layout options for `renderSvg` and related methods. */
public data class MermanSvgOptions(
    public val profile: MermanSvgProfile? = null,
    public val layoutBackend: MermanLayoutBackend? = null,
) {
    /** Encodes Options JSON v4, omitting unset groups so engine defaults apply. */
    public fun toOptionsJson(): String = encode(null, null)

    private fun encode(preferShoal: Boolean?, compatibility: String?): String {
        val options = JSONObject().put("version", MERMAN_BINDING_OPTIONS_SCHEMA_VERSION)
        profile?.let { options.put("svg", JSONObject().put("profile", it.wireValue)) }
        val layout = JSONObject()
        layoutBackend?.let { layout.put("backend", it.wireValue) }
        preferShoal?.let { layout.put("prefer_shoal", it) }
        if (layout.length() > 0) options.put("layout", layout)
        compatibility?.let { options.put("compatibility", it) }
        return options.toString()
    }

    /** Separate value type preserves the original constructor, equality and copy methods. */
    public data class Request(
        public val options: MermanSvgOptions,
        public val preferShoal: Boolean?,
        public val compatibility: String?,
    ) {
        public fun toOptionsJson(): String = options.encode(preferShoal, compatibility)
    }

    public companion object {
        public fun mixedFamily(preferShoal: Boolean? = null, compatibility: String? = null): Request =
            configured(profile = MermanSvgProfile.AUTO, preferShoal = preferShoal, compatibility = compatibility)

        public fun configured(
            profile: MermanSvgProfile? = null,
            layoutBackend: MermanLayoutBackend? = null,
            preferShoal: Boolean? = null,
            compatibility: String? = null,
        ): Request = Request(MermanSvgOptions(profile, layoutBackend), preferShoal, compatibility)
    }
}
