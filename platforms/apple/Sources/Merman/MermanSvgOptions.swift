import Foundation

/// SVG producer selection for an Options JSON request.
public enum MermanSvgProfile: String, Sendable {
    case parity
    case compact
    case auto
}

/// Default layout backend for a request. Source configuration can override it.
public enum MermanLayoutBackend: String, Sendable {
    case dagre
    case elk
    case cytoscape = "cose-bilkent"
    case shoal
    case grid
    case layered
}

/// Input semantic compatibility policy for an Options JSON request.
public enum MermanCompatibility: String, Sendable {
    case mermaid12 = "mermaid-12"
    case mermaid13 = "mermaid-13"
}

/// Validation errors thrown when merging options onto `baseOptionsJson`.
public enum MermanSvgOptionsError: Error, Sendable, Equatable {
    case invalidBaseOptionsJson
    case unsupportedOptionsVersion
    case invalidOptionGroup(String)
}

/// Request-local SVG, DrawList, theme, and layout options for `renderSvg` and related methods.
public struct MermanSvgOptions: Sendable {
    public let profile: MermanSvgProfile?
    public let layoutBackend: MermanLayoutBackend?

    public init(profile: MermanSvgProfile? = nil, layoutBackend: MermanLayoutBackend? = nil) {
        self.profile = profile
        self.layoutBackend = layoutBackend
    }

    public private(set) var preferShoal: Bool?
    public private(set) var compatibility: String?
    public private(set) var compatibilityPolicy: MermanCompatibility?
    public private(set) var drawListExpandMarkers: Bool?
    public private(set) var theme: String?
    public private(set) var background: String?
    public private(set) var fitWidth: Bool?
    public private(set) var baseOptionsJson: String?

    public static func mixedFamily(preferShoal: Bool? = nil, compatibility: String? = nil) -> Self {
        configured(profile: .auto, preferShoal: preferShoal, compatibility: compatibility)
    }

    public static func mixedFamily(
        preferShoal: Bool? = nil,
        compatibility: MermanCompatibility,
        drawListExpandMarkers: Bool? = nil,
        theme: String? = nil,
        background: String? = nil,
        fitWidth: Bool? = nil,
        baseOptionsJson: String? = nil
    ) -> Self {
        configured(
            profile: .auto,
            preferShoal: preferShoal,
            compatibility: compatibility,
            drawListExpandMarkers: drawListExpandMarkers,
            theme: theme,
            background: background,
            fitWidth: fitWidth,
            baseOptionsJson: baseOptionsJson
        )
    }

    public static func configured(
        profile: MermanSvgProfile? = nil,
        layoutBackend: MermanLayoutBackend? = nil,
        preferShoal: Bool? = nil,
        compatibility: String? = nil,
        drawListExpandMarkers: Bool? = nil,
        theme: String? = nil,
        background: String? = nil,
        fitWidth: Bool? = nil,
        baseOptionsJson: String? = nil
    ) -> Self {
        var options = Self(profile: profile, layoutBackend: layoutBackend)
        options.preferShoal = preferShoal
        options.compatibility = compatibility
        options.drawListExpandMarkers = drawListExpandMarkers
        options.theme = theme
        options.background = background
        options.fitWidth = fitWidth
        options.baseOptionsJson = baseOptionsJson
        return options
    }

    public static func configured(
        profile: MermanSvgProfile? = nil,
        layoutBackend: MermanLayoutBackend? = nil,
        preferShoal: Bool? = nil,
        compatibility: MermanCompatibility,
        drawListExpandMarkers: Bool? = nil,
        theme: String? = nil,
        background: String? = nil,
        fitWidth: Bool? = nil,
        baseOptionsJson: String? = nil
    ) -> Self {
        var options = Self(profile: profile, layoutBackend: layoutBackend)
        options.preferShoal = preferShoal
        options.compatibility = compatibility.rawValue
        options.compatibilityPolicy = compatibility
        options.drawListExpandMarkers = drawListExpandMarkers
        options.theme = theme
        options.background = background
        options.fitWidth = fitWidth
        options.baseOptionsJson = baseOptionsJson
        return options
    }

    /// Encodes Options JSON v4, omitting unset groups so engine defaults apply.
    public func optionsJson() throws -> String {
        try encodeOptionsJson(baseOptionsJson: baseOptionsJson)
    }

    /// Encodes Options JSON v4 by merging configured fields onto `baseOptionsJson`.
    public func optionsJson(merging baseOptionsJson: String) throws -> String {
        try encodeOptionsJson(baseOptionsJson: baseOptionsJson)
    }

    private func encodeOptionsJson(baseOptionsJson: String?) throws -> String {
        var options: [String: Any]
        if let baseOptionsJson {
            let parsed: Any
            do {
                parsed = try JSONSerialization.jsonObject(with: Data(baseOptionsJson.utf8))
            } catch {
                throw MermanSvgOptionsError.invalidBaseOptionsJson
            }
            guard let object = parsed as? [String: Any] else {
                throw MermanSvgOptionsError.invalidBaseOptionsJson
            }
            options = object
            if let rawVersion = options["version"] {
                guard let number = rawVersion as? NSNumber else {
                    throw MermanSvgOptionsError.unsupportedOptionsVersion
                }
                let isBool = type(of: number) == type(of: NSNumber(value: true))
                let objCType = String(cString: number.objCType)
                if isBool || objCType == "d" || objCType == "f" || number.intValue != 4 || number.doubleValue != 4.0 {
                    throw MermanSvgOptionsError.unsupportedOptionsVersion
                }
            } else {
                options["version"] = 4
            }
        } else {
            options = ["version": 4]
        }

        if let profile {
            try Self.mergeGroup("svg", into: &options) { svg in
                svg["profile"] = profile.rawValue
            }
        }
        if layoutBackend != nil || preferShoal != nil || fitWidth != nil {
            try Self.mergeGroup("layout", into: &options) { layout in
                if let layoutBackend { layout["backend"] = layoutBackend.rawValue }
                if let preferShoal { layout["prefer_shoal"] = preferShoal }
                if let fitWidth { layout["adaptation"] = fitWidth ? "fit-width" : "none" }
            }
        }
        if let drawListExpandMarkers {
            try Self.mergeGroup("draw_list", into: &options) { drawList in
                drawList["expand_markers"] = drawListExpandMarkers
            }
        }
        if let resolvedCompatibility = compatibilityPolicy?.rawValue ?? compatibility {
            options["compatibility"] = resolvedCompatibility
        }
        if let theme { options["theme"] = theme }
        if let background { options["background"] = background }
        return String(decoding: try JSONSerialization.data(withJSONObject: options), as: UTF8.self)
    }

    private static func mergeGroup(
        _ key: String,
        into options: inout [String: Any],
        apply: (inout [String: Any]) -> Void
    ) throws {
        var group: [String: Any]
        if let existing = options[key], !(existing is NSNull) {
            guard let object = existing as? [String: Any] else {
                throw MermanSvgOptionsError.invalidOptionGroup(key)
            }
            group = object
        } else {
            group = [:]
        }
        apply(&group)
        options[key] = group
    }
}
