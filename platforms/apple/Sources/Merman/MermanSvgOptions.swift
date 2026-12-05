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

    /// Encodes Options JSON v4, omitting unset groups so engine defaults apply.
    public func optionsJson() throws -> String {
        var options: [String: Any] = ["version": 4]
        if let profile {
            options["svg"] = ["profile": profile.rawValue]
        }
        if let layoutBackend {
            options["layout"] = ["backend": layoutBackend.rawValue]
        }
        return String(decoding: try JSONSerialization.data(withJSONObject: options), as: UTF8.self)
    }
}
