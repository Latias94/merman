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
    public fun toOptionsJson(): String {
        val options = JSONObject().put("version", MERMAN_BINDING_OPTIONS_SCHEMA_VERSION)
        profile?.let { options.put("svg", JSONObject().put("profile", it.wireValue)) }
        layoutBackend?.let { options.put("layout", JSONObject().put("backend", it.wireValue)) }
        return options.toString()
    }
}
