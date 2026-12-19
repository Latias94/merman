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

/// Request-local SVG and layout options for `renderSvg` and related methods.
public struct MermanSvgOptions: Sendable {
    public let profile: MermanSvgProfile?
    public let layoutBackend: MermanLayoutBackend?

    public init(profile: MermanSvgProfile? = nil, layoutBackend: MermanLayoutBackend? = nil) {
        self.profile = profile
        self.layoutBackend = layoutBackend
    }

    public private(set) var preferShoal: Bool?
    public private(set) var compatibility: String?

    public static func mixedFamily(preferShoal: Bool? = nil, compatibility: String? = nil) -> Self {
        configured(profile: .auto, preferShoal: preferShoal, compatibility: compatibility)
    }

    public static func configured(
        profile: MermanSvgProfile? = nil, layoutBackend: MermanLayoutBackend? = nil,
        preferShoal: Bool? = nil, compatibility: String? = nil
    ) -> Self {
        var options = Self(profile: profile, layoutBackend: layoutBackend)
        options.preferShoal = preferShoal
        options.compatibility = compatibility
        return options
    }

    /// Encodes Options JSON v4, omitting unset groups so engine defaults apply.
    public func optionsJson() throws -> String {
        var options: [String: Any] = ["version": 4]
        if let profile {
            options["svg"] = ["profile": profile.rawValue]
        }
        var layout: [String: Any] = [:]
        if let layoutBackend { layout["backend"] = layoutBackend.rawValue }
        if let preferShoal { layout["prefer_shoal"] = preferShoal }
        if !layout.isEmpty { options["layout"] = layout }
        if let compatibility { options["compatibility"] = compatibility }
        return String(decoding: try JSONSerialization.data(withJSONObject: options), as: UTF8.self)
    }
}
