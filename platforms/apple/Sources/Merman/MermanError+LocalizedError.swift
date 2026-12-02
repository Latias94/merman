import Foundation

extension MermanError: LocalizedError {
    public var errorDescription: String? { message }

    public var code: Int32 {
        switch self {
        case let .Binding(code, _, _, _, _, _, _, _, _, _): return code
        }
    }

    public var codeName: String {
        switch self {
        case let .Binding(_, codeName, _, _, _, _, _, _, _, _): return codeName
        }
    }

    public var kind: MermanErrorKind {
        switch self {
        case let .Binding(_, _, kind, _, _, _, _, _, _, _): return kind
        }
    }

    public var capabilityId: String? {
        switch self {
        case let .Binding(_, _, _, capabilityId, _, _, _, _, _, _): return capabilityId
        }
    }

    public var detailsJson: String? {
        switch self {
        case let .Binding(_, _, _, _, _, _, _, _, detailsJson, _): return detailsJson
        }
    }

    public var message: String {
        switch self {
        case let .Binding(_, _, _, _, _, _, _, _, _, message): return message
        }
    }
}
