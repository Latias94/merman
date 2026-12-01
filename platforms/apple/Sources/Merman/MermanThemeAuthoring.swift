#if canImport(Darwin)
import CoreFoundation
#endif
import Foundation

/// Supported appearance variants for native Theme v2 documents and presets.
public enum MermanThemeAppearance: String, Equatable, Hashable, Sendable, Codable, CaseIterable {
    case light
    case dark
}

/// Client-side contract errors raised when encoding or validating Theme v2 authoring payloads.
public enum MermanThemeAuthoringError: Error, LocalizedError, Equatable, Hashable, Sendable {
    case invalidJsonObject(String)
    case invalidThemeDocument(String)
    case invalidResolutionResponse(String)

    public var errorDescription: String? {
        switch self {
        case let .invalidJsonObject(message),
             let .invalidThemeDocument(message),
             let .invalidResolutionResponse(message):
            return message
        }
    }
}

/// An editable Theme v2 document carried as JSON text.
///
/// Retaining the raw JSON text allows `resolveTheme` to report accurate document-relative
/// `line`, `column`, and `path` diagnostics even for malformed JSON or duplicate keys.
public struct MermanThemeDocument: Equatable, Hashable, Sendable {
    public let jsonText: String

    /// Keeps the original text without parsing it, even if it is not valid JSON.
    public init(jsonText: String) {
        self.jsonText = jsonText
    }

    /// Snapshots an edited JSON object as UTF-8 document text.
    public init(jsonObject: [String: Any]) throws {
        guard JSONSerialization.isValidJSONObject(jsonObject) else {
            throw MermanThemeAuthoringError.invalidJsonObject(
                "theme document must contain valid JSON values"
            )
        }
        let data: Data
        do {
            data = try JSONSerialization.data(withJSONObject: jsonObject, options: [.sortedKeys])
        } catch {
            throw MermanThemeAuthoringError.invalidJsonObject(
                "failed to encode theme document JSON: \(error.localizedDescription)"
            )
        }
        guard let text = String(data: data, encoding: .utf8) else {
            throw MermanThemeAuthoringError.invalidJsonObject(
                "encoded theme document is not valid UTF-8"
            )
        }
        self.jsonText = text
    }

    /// Decodes a fresh, editable JSON object without modifying `jsonText`.
    public func jsonObject() throws -> [String: Any] {
        try decodeJsonObject(
            Data(jsonText.utf8),
            error: MermanThemeAuthoringError.invalidThemeDocument
        )
    }
}

/// Request options for compiling a Theme v2 document through `resolveTheme`.
public struct MermanThemeResolveOptions: Equatable, Hashable, Sendable {
    public var appearance: MermanThemeAppearance?
    public var autoFixContrast: Bool
    public var expand: Bool

    public init(
        appearance: MermanThemeAppearance? = nil,
        autoFixContrast: Bool = false,
        expand: Bool = false
    ) {
        self.appearance = appearance
        self.autoFixContrast = autoFixContrast
        self.expand = expand
    }
}

/// Resolved Theme v2 settings and compiler notices for a valid document.
public struct MermanThemeResolutionSuccess: Equatable, Hashable, Sendable {
    /// Complete native response bytes, including additive fields unknown to this SDK version.
    public let rawJsonData: Data
    public let contrastGrade: String?
    public let expandedDocument: MermanThemeDocument?
    public let fixedDocument: MermanThemeDocument?

    /// Decodes a fresh copy of the complete native response object.
    public func jsonObject() throws -> [String: Any] {
        try decodeJsonObject(
            rawJsonData,
            error: MermanThemeAuthoringError.invalidResolutionResponse
        )
    }

    /// Decodes a fresh copy of the resolved Theme v2 settings object.
    public func resolvedObject() throws -> [String: Any] {
        let root = try jsonObject()
        guard let resolved = root["resolved"] as? [String: Any] else {
            throw MermanThemeAuthoringError.invalidResolutionResponse(
                "theme resolution `resolved` must be a JSON object"
            )
        }
        return resolved
    }

    /// Decodes a fresh list of compiler contrast and adjustment notices.
    public func notices() throws -> [[String: Any]] {
        let root = try jsonObject()
        guard let rawNotices = root["notices"] as? [Any] else {
            throw MermanThemeAuthoringError.invalidResolutionResponse(
                "theme resolution `notices` must be a JSON array"
            )
        }
        var notices: [[String: Any]] = []
        notices.reserveCapacity(rawNotices.count)
        for item in rawNotices {
            guard let notice = item as? [String: Any] else {
                throw MermanThemeAuthoringError.invalidResolutionResponse(
                    "theme resolution notice entries must be JSON objects"
                )
            }
            notices.append(notice)
        }
        return notices
    }

    /// Decodes a fresh list of compiler contrast rows, when present in the native response.
    public func contrastRows() throws -> [[String: Any]]? {
        let root = try jsonObject()
        guard let rawValue = root["contrast_rows"], !(rawValue is NSNull) else {
            return nil
        }
        guard let rawRows = rawValue as? [Any] else {
            throw MermanThemeAuthoringError.invalidResolutionResponse(
                "theme resolution `contrast_rows` must be a JSON array or null"
            )
        }
        var rows: [[String: Any]] = []
        rows.reserveCapacity(rawRows.count)
        for item in rawRows {
            guard let row = item as? [String: Any] else {
                throw MermanThemeAuthoringError.invalidResolutionResponse(
                    "theme resolution `contrast_rows` entries must be JSON objects"
                )
            }
            rows.append(row)
        }
        return rows
    }
}

/// A compiler diagnostic for an invalid Theme v2 document, with any source location.
public struct MermanThemeResolutionDiagnostic: Equatable, Hashable, Sendable {
    /// Complete native response bytes, including additive fields unknown to this SDK version.
    public let rawJsonData: Data
    public let message: String
    public let path: String?
    public let line: Int?
    public let column: Int?

    /// Decodes a fresh copy of the complete native diagnostic object.
    public func jsonObject() throws -> [String: Any] {
        try decodeJsonObject(
            rawJsonData,
            error: MermanThemeAuthoringError.invalidResolutionResponse
        )
    }
}

/// The native result of compiling a Theme v2 document.
///
/// Document diagnostics are returned as `.diagnostic(...)` values. Operation failures still throw
/// `MermanError`.
public enum MermanThemeResolution: Equatable, Hashable, Sendable {
    case success(MermanThemeResolutionSuccess)
    case diagnostic(MermanThemeResolutionDiagnostic)

    public var rawJsonData: Data {
        switch self {
        case let .success(success):
            return success.rawJsonData
        case let .diagnostic(diagnostic):
            return diagnostic.rawJsonData
        }
    }

    /// Decodes a fresh copy of the complete native response object, including additive fields.
    public func jsonObject() throws -> [String: Any] {
        try decodeJsonObject(
            rawJsonData,
            error: MermanThemeAuthoringError.invalidResolutionResponse
        )
    }

    /// Validates and decodes the native `resolve-theme` JSON response payload.
    public static func decode(from data: Data) throws -> MermanThemeResolution {
        let root = try decodeJsonObject(
            data,
            error: MermanThemeAuthoringError.invalidResolutionResponse
        )
        guard let ok = strictJsonBool(root["ok"]) else {
            throw MermanThemeAuthoringError.invalidResolutionResponse(
                "theme resolution `ok` must be a JSON boolean"
            )
        }
        if ok {
            guard root["resolved"] is [String: Any] else {
                throw MermanThemeAuthoringError.invalidResolutionResponse(
                    "theme resolution `resolved` must be a JSON object"
                )
            }
            guard let rawNotices = root["notices"] as? [Any],
                  rawNotices.allSatisfy({ $0 is [String: Any] }) else {
                throw MermanThemeAuthoringError.invalidResolutionResponse(
                    "theme resolution `notices` must be a JSON array of objects"
                )
            }
            let contrastGrade = try optionalJsonString(root["contrast_grade"], field: "contrast_grade")
            if let rawRows = root["contrast_rows"], !(rawRows is NSNull) {
                guard let rows = rawRows as? [Any],
                      rows.allSatisfy({ $0 is [String: Any] }) else {
                    throw MermanThemeAuthoringError.invalidResolutionResponse(
                        "theme resolution `contrast_rows` must be a JSON array of objects or null"
                    )
                }
            }
            let expandedDocument = try optionalThemeDocument(
                root["expanded_document"],
                field: "expanded_document"
            )
            let fixedDocument = try optionalThemeDocument(
                root["fixed_document"],
                field: "fixed_document"
            )
            return .success(MermanThemeResolutionSuccess(
                rawJsonData: data,
                contrastGrade: contrastGrade,
                expandedDocument: expandedDocument,
                fixedDocument: fixedDocument
            ))
        } else {
            guard let message = root["message"] as? String else {
                throw MermanThemeAuthoringError.invalidResolutionResponse(
                    "theme resolution diagnostic `message` must be a JSON string"
                )
            }
            let path = try optionalJsonString(root["path"], field: "path")
            let line = try optionalJsonInt(root["line"], field: "line")
            let column = try optionalJsonInt(root["column"], field: "column")
            return .diagnostic(MermanThemeResolutionDiagnostic(
                rawJsonData: data,
                message: message,
                path: path,
                line: line,
                column: column
            ))
        }
    }
}

public extension MermanProtocol {
    /// Exports a built-in Theme v2 preset as an editable document carrying all of its appearances.
    func exportThemePreset(
        _ presetId: String,
        control: MermanOperationControl? = nil
    ) throws -> MermanThemeDocument {
        try exportThemePresetWith(presetId: presetId, control: control, execute: execute(request:))
    }

    /// Resolves and validates a Theme v2 document using labeled authoring options.
    func resolveTheme(
        _ document: MermanThemeDocument,
        appearance: MermanThemeAppearance? = nil,
        autoFixContrast: Bool = false,
        expand: Bool = false,
        control: MermanOperationControl? = nil
    ) throws -> MermanThemeResolution {
        try resolveThemeWith(
            document: document,
            options: MermanThemeResolveOptions(
                appearance: appearance,
                autoFixContrast: autoFixContrast,
                expand: expand
            ),
            control: control,
            execute: execute(request:)
        )
    }

    /// Resolves and validates a Theme v2 document using a typed options value.
    func resolveTheme(
        _ document: MermanThemeDocument,
        options: MermanThemeResolveOptions,
        control: MermanOperationControl? = nil
    ) throws -> MermanThemeResolution {
        try resolveThemeWith(
            document: document,
            options: options,
            control: control,
            execute: execute(request:)
        )
    }
}

public extension MermanEngineProtocol {
    /// Exports a built-in Theme v2 preset as an editable document carrying all of its appearances.
    func exportThemePreset(
        _ presetId: String,
        control: MermanOperationControl? = nil
    ) throws -> MermanThemeDocument {
        try exportThemePresetWith(presetId: presetId, control: control, execute: execute(request:))
    }

    /// Resolves and validates a Theme v2 document using labeled authoring options.
    func resolveTheme(
        _ document: MermanThemeDocument,
        appearance: MermanThemeAppearance? = nil,
        autoFixContrast: Bool = false,
        expand: Bool = false,
        control: MermanOperationControl? = nil
    ) throws -> MermanThemeResolution {
        try resolveThemeWith(
            document: document,
            options: MermanThemeResolveOptions(
                appearance: appearance,
                autoFixContrast: autoFixContrast,
                expand: expand
            ),
            control: control,
            execute: execute(request:)
        )
    }

    /// Resolves and validates a Theme v2 document using a typed options value.
    func resolveTheme(
        _ document: MermanThemeDocument,
        options: MermanThemeResolveOptions,
        control: MermanOperationControl? = nil
    ) throws -> MermanThemeResolution {
        try resolveThemeWith(
            document: document,
            options: options,
            control: control,
            execute: execute(request:)
        )
    }
}

private let exportThemePresetOperationId = "export-theme-preset"
private let resolveThemeOperationId = "resolve-theme"

private func exportThemePresetWith(
    presetId: String,
    control: MermanOperationControl?,
    execute: (MermanOperationRequestV4) throws -> MermanOperationResult
) throws -> MermanThemeDocument {
    let result = try execute(MermanOperationRequestV4(
        operationId: exportThemePresetOperationId,
        source: presetId,
        uri: nil,
        optionsJson: nil,
        control: control
    ))
    guard let text = String(data: result.data, encoding: .utf8) else {
        throw MermanThemeAuthoringError.invalidThemeDocument(
            "exported theme preset is not valid UTF-8"
        )
    }
    return MermanThemeDocument(jsonText: text)
}

private func resolveThemeWith(
    document: MermanThemeDocument,
    options: MermanThemeResolveOptions,
    control: MermanOperationControl?,
    execute: (MermanOperationRequestV4) throws -> MermanOperationResult
) throws -> MermanThemeResolution {
    var payload: [String: Any] = ["document": document.jsonText]
    if let appearance = options.appearance {
        payload["appearance"] = appearance.rawValue
    }
    if options.autoFixContrast {
        payload["auto_fix_contrast"] = true
    }
    if options.expand {
        payload["expand"] = true
    }
    let requestData: Data
    do {
        requestData = try JSONSerialization.data(withJSONObject: payload)
    } catch {
        throw MermanThemeAuthoringError.invalidJsonObject(
            "failed to encode resolve-theme request: \(error.localizedDescription)"
        )
    }
    let requestJson = String(decoding: requestData, as: UTF8.self)
    let result = try execute(MermanOperationRequestV4(
        operationId: resolveThemeOperationId,
        source: requestJson,
        uri: nil,
        optionsJson: nil,
        control: control
    ))
    return try MermanThemeResolution.decode(from: result.data)
}

private func decodeJsonObject(
    _ data: Data,
    error makeError: (String) -> MermanThemeAuthoringError
) throws -> [String: Any] {
    let parsed: Any
    do {
        parsed = try JSONSerialization.jsonObject(with: data)
    } catch {
        throw makeError("invalid JSON payload: \(error.localizedDescription)")
    }
    guard let object = parsed as? [String: Any] else {
        throw makeError("expected a JSON object")
    }
    return object
}

private func strictJsonBool(_ value: Any?) -> Bool? {
    #if canImport(Darwin)
    guard let number = value as? NSNumber else { return nil }
    guard CFGetTypeID(number) == CFBooleanGetTypeID() else { return nil }
    return number.boolValue
    #else
    return value as? Bool
    #endif
}

private func strictJsonInt(_ value: Any?) -> Int? {
    #if canImport(Darwin)
    guard let number = value as? NSNumber else { return nil }
    guard CFGetTypeID(number) != CFBooleanGetTypeID() else { return nil }
    let doubleValue = number.doubleValue
    guard doubleValue.isFinite, doubleValue.rounded() == doubleValue else { return nil }
    return Int(exactly: number)
    #else
    if value is Bool { return nil }
    if let integer = value as? Int { return integer }
    if let number = value as? NSNumber {
        let doubleValue = number.doubleValue
        guard doubleValue.isFinite, doubleValue.rounded() == doubleValue else { return nil }
        return Int(exactly: number)
    }
    return nil
    #endif
}

private func optionalJsonString(_ value: Any?, field: String) throws -> String? {
    guard let value, !(value is NSNull) else { return nil }
    guard let string = value as? String else {
        throw MermanThemeAuthoringError.invalidResolutionResponse(
            "theme resolution `\(field)` must be a JSON string or null"
        )
    }
    return string
}

private func optionalJsonInt(_ value: Any?, field: String) throws -> Int? {
    guard let value, !(value is NSNull) else { return nil }
    guard let integer = strictJsonInt(value) else {
        throw MermanThemeAuthoringError.invalidResolutionResponse(
            "theme resolution `\(field)` must be an integer or null"
        )
    }
    return integer
}

private func optionalThemeDocument(_ value: Any?, field: String) throws -> MermanThemeDocument? {
    guard let value, !(value is NSNull) else { return nil }
    guard let object = value as? [String: Any] else {
        throw MermanThemeAuthoringError.invalidResolutionResponse(
            "theme resolution `\(field)` must be a JSON object or null"
        )
    }
    return try MermanThemeDocument(jsonObject: object)
}
