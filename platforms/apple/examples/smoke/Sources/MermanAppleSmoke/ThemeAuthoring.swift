import Foundation
import Merman

func verifyThemeV2(client: Merman, engine: MermanEngine) throws {
    let catalogJson = try client.themeCatalogJson()
    let engineCatalogJson = try engine.themeCatalogJson()
    let catalog = try themeObject(Data(catalogJson.utf8))
    guard catalogJson == engineCatalogJson,
          catalog["schema_version"] as? Int == 2,
          let presets = catalog["presets"] as? [[String: Any]], presets.count == 21,
          (catalog["mermaid_themes"] as? [String])?.count == 11,
          let families = catalog["families"] as? [[String: Any]],
          families.contains(where: { $0["id"] as? String == "flowchart" && ($0["capabilities"] as? Int ?? 0) > 0 }),
          let studio = presets.first(where: { $0["id"] as? String == "studio" }),
          studio["appearances"] as? [String] == ["light", "dark"],
          studio["default_appearance"] as? String == "light",
          (studio["swatches"] as? [String])?.count == 6 else {
        throw ThemeSmokeError.failed("unexpected theme v2 catalog")
    }

    try verifyThemeAuthoringContract()

    let consumers: [(
        String,
        (MermanOperationRequestV4) throws -> MermanOperationResult,
        (String) throws -> MermanThemeDocument,
        (MermanThemeDocument, MermanThemeResolveOptions) throws -> MermanThemeResolution
    )] = [
        (
            "one-shot",
            client.execute(request:),
            { try client.exportThemePreset($0) },
            { try client.resolveTheme($0, options: $1) }
        ),
        (
            "reusable",
            engine.execute(request:),
            { try engine.exportThemePreset($0) },
            { try engine.resolveTheme($0, options: $1) }
        ),
    ]
    for (name, execute, exportThemePreset, resolveTheme) in consumers {
        func run(_ operationId: String, _ source: String, options: [String: Any]? = nil) throws -> MermanOperationResult {
            try execute(MermanOperationRequestV4(
                operationId: operationId, source: source, uri: nil,
                optionsJson: options.map(themeJSON), control: nil
            ))
        }

        let exportedDoc = try exportThemePreset("studio")
        let rawExport = try run("export-theme-preset", "studio")
        let document = try exportedDoc.jsonObject()
        guard rawExport.operationId == "export-theme-preset", rawExport.mediaType == "application/json",
              exportedDoc.jsonText == String(decoding: rawExport.data, as: UTF8.self),
              document["schema_version"] as? Int == 2, document["id"] as? String == "studio",
              let appearances = document["appearances"] as? [String: Any],
              Set(appearances.keys) == Set(["light", "dark"]) else {
            throw ThemeSmokeError.failed("\(name) did not export the editable preset")
        }
        for input in [exportedDoc, try MermanThemeDocument(jsonObject: document)] {
            let resolution = try resolveTheme(
                input,
                MermanThemeResolveOptions(appearance: .dark, expand: true)
            )
            guard case let .success(success) = resolution,
                  try success.resolvedObject()["appearance"] as? String == "dark",
                  success.expandedDocument != nil else {
                throw ThemeSmokeError.failed("\(name) could not resolve Studio Dark")
            }
        }

        let lowContrast = try MermanThemeDocument(jsonObject: [
            "schema_version": 2,
            "extends": "studio",
            "roles": ["text.primary": "#FFFFFF"],
        ])
        for (autoFix, noticeKind) in [(false, "low_contrast"), (true, "contrast_adjusted")] {
            let resolution = try resolveTheme(
                lowContrast,
                MermanThemeResolveOptions(autoFixContrast: autoFix)
            )
            guard case let .success(success) = resolution,
                  let grade = success.contrastGrade,
                  (autoFix ? grade != "warning" : grade == "warning"),
                  let rows = try success.contrastRows(),
                  rows.count == 13,
                  (autoFix ? success.fixedDocument != nil : success.fixedDocument == nil),
                  try success.notices().contains(where: {
                      $0["kind"] as? String == noticeKind && $0["foreground"] as? String == "text.primary"
                  }) else {
                throw ThemeSmokeError.failed("\(name) did not forward autoFixContrast=\(autoFix)")
            }
        }

        for (text, column, path, message) in [
            ("{\n  \"schema_version\": 2,\n  \"extends\": ]\n}", 14, "extends", "expected value"),
            ("{\n  \"schema_version\": 2,\n  \"schema_version\": 2\n}", 18, ".", "duplicate key"),
        ] {
            let result = try resolveTheme(
                MermanThemeDocument(jsonText: text),
                MermanThemeResolveOptions()
            )
            guard case let .diagnostic(diagnostic) = result,
                  diagnostic.line == 3,
                  diagnostic.column == column,
                  diagnostic.path == path,
                  diagnostic.message.contains(message) else {
                throw ThemeSmokeError.failed("\(name) lost document-relative diagnostics: \(result)")
            }
        }

        let source = "---\nconfig:\n  layout: dagre\n---\nflowchart LR\nA[Review] --> B[Publish]"
        let rendered = try run("svg", source, options: [
            "theme": ["document": document, "appearance": "dark"],
            "background": "#123456",
        ])
        let metadata = try themeObject(Data(rendered.metadata.rawJson.utf8))
        guard let outcome = metadata["theme_outcome"] as? [String: Any],
              outcome["mode"] as? String == "merman_native",
              outcome["appearance"] as? String == "dark",
              outcome["notices"] is [Any] else {
            throw ThemeSmokeError.failed("\(name) lost the SVG theme outcome")
        }
        let svg = try XMLDocument(data: rendered.data, options: [.nodeLoadExternalEntitiesNever])
        let fills = try svg.nodes(forXPath:
            "//*[local-name()='g' and @class='merman-theme-canvas']/*[local-name()='rect'][1]/@fill"
        )
        guard fills.first?.stringValue?.lowercased() == "#123456" else {
            throw ThemeSmokeError.failed("\(name) background did not replace the theme canvas")
        }
    }
    print("Apple Theme v2 authoring smoke passed")
}

func themeJSON(_ value: [String: Any]) throws -> String {
    String(decoding: try JSONSerialization.data(withJSONObject: value), as: UTF8.self)
}

func themeObject(_ data: Data) throws -> [String: Any] {
    guard let object = try JSONSerialization.jsonObject(with: data) as? [String: Any] else {
        throw ThemeSmokeError.failed("expected a JSON object")
    }
    return object
}

private func verifyThemeAuthoringContract() throws {
    let original = "{\r\n  \"schema_version\": 2, \"name\": \"雪\"\r\n}\r\n"
    let document = MermanThemeDocument(jsonText: original)
    var edit = try document.jsonObject()
    edit["name"] = "Edited"
    let edited = try MermanThemeDocument(jsonObject: edit)
    edit["name"] = "Later"
    guard document.jsonText == original,
          try document.jsonObject()["name"] as? String == "雪",
          try edited.jsonObject()["name"] as? String == "Edited" else {
        throw ThemeSmokeError.failed("MermanThemeDocument lost original or edited text")
    }

    let successData = Data(
        """
        {"ok":true,"resolved":{"appearance":"dark"},"notices":[{"kind":"future_notice"}],"contrast_grade":"AA","contrast_rows":[{"foreground":"text.primary","background":"surface.canvas","ratio":8.5}],"future_field":42}
        """.utf8
    )
    guard case let .success(success) = try MermanThemeResolution.decode(from: successData),
          try success.resolvedObject()["appearance"] as? String == "dark",
          try success.notices().first?["kind"] as? String == "future_notice",
          success.contrastGrade == "AA",
          try success.contrastRows()?.first?["foreground"] as? String == "text.primary",
          try success.jsonObject()["future_field"] as? Int == 42 else {
        throw ThemeSmokeError.failed("MermanThemeResolution.decode lost success fields")
    }

    for invalid in [
        #"{"ok":"true","resolved":{},"notices":[]}"#,
        #"{"ok":1,"resolved":{},"notices":[]}"#,
        #"{"ok":true,"resolved":[],"notices":[]}"#,
        #"{"ok":true,"resolved":{},"notices":["invalid"]}"#,
        #"{"ok":false,"message":"invalid","line":"3"}"#,
        #"{"ok":false,"message":"invalid","line":true}"#,
    ] {
        do {
            _ = try MermanThemeResolution.decode(from: Data(invalid.utf8))
            throw ThemeSmokeError.failed("accepted malformed theme resolution: \(invalid)")
        } catch is MermanThemeAuthoringError {
            continue
        }
    }
}

private enum ThemeSmokeError: Error {
    case failed(String)
}
