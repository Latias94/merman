import Foundation

@main
enum MermanSvgOptionsTests {
    private static func expect(_ options: MermanSvgOptions, _ expected: NSDictionary) throws {
        let decoded = try JSONSerialization.jsonObject(with: Data(options.optionsJson().utf8)) as? NSDictionary
        precondition(decoded == expected, "Unexpected options JSON for \(options)")
    }

    private static func testProfileOptions() throws {
        try expect(MermanSvgOptions(), ["version": 4])
        let profiles: [(MermanSvgProfile, String)] = [(.parity, "parity"), (.compact, "compact"), (.auto, "auto")]
        for (profile, id) in profiles {
            try expect(MermanSvgOptions(profile: profile), [
                "version": 4, "svg": ["profile": id],
            ])
        }
    }

    private static func testLayoutOptions() throws {
        let backends: [(MermanLayoutBackend, String)] = [
            (.dagre, "dagre"), (.elk, "elk"), (.cytoscape, "cose-bilkent"),
            (.shoal, "shoal"), (.grid, "grid"), (.layered, "layered"),
        ]
        for (backend, id) in backends {
            try expect(MermanSvgOptions(layoutBackend: backend), [
                "version": 4, "layout": ["backend": id],
            ])
        }
        try expect(MermanSvgOptions(profile: .auto, layoutBackend: .shoal), [
            "version": 4, "svg": ["profile": "auto"], "layout": ["backend": "shoal"],
        ])
    }

    static func main() throws {
        try testProfileOptions()
        try testLayoutOptions()
        try expect(.mixedFamily(), ["version": 4, "svg": ["profile": "auto"]])
        try expect(.mixedFamily(preferShoal: false, compatibility: "mermaid-12"), [
            "version": 4, "svg": ["profile": "auto"], "layout": ["prefer_shoal": false],
            "compatibility": "mermaid-12",
        ])
        try expect(.configured(layoutBackend: .dagre, preferShoal: true), [
            "version": 4, "layout": ["backend": "dagre", "prefer_shoal": true] as [String: Any],
        ])
        try testTypedCompatibilityAndBaseMerge()
        print("Swift SVG options tests passed")
    }

    private static func testTypedCompatibilityAndBaseMerge() throws {
        let base = #"{"svg":{"diagram_id":"preview"},"layout":{"container_width":640},"site_config":{"theme":"neutral"}}"#
        let merged = MermanSvgOptions.configured(
            profile: .compact,
            layoutBackend: .shoal,
            preferShoal: true,
            compatibility: .mermaid12,
            drawListExpandMarkers: true,
            theme: "studio",
            background: "transparent",
            fitWidth: true,
            baseOptionsJson: base
        )
        try expect(merged, [
            "version": 4,
            "compatibility": "mermaid-12",
            "theme": "studio",
            "background": "transparent",
            "svg": ["diagram_id": "preview", "profile": "compact"],
            "layout": ["container_width": 640, "backend": "shoal", "prefer_shoal": true, "adaptation": "fit-width"] as [String: Any],
            "draw_list": ["expand_markers": true],
            "site_config": ["theme": "neutral"],
        ])
        try expect(.mixedFamily(preferShoal: false, compatibility: .mermaid13, fitWidth: false), [
            "version": 4,
            "compatibility": "mermaid-13",
            "svg": ["profile": "auto"],
            "layout": ["prefer_shoal": false, "adaptation": "none"] as [String: Any],
        ])
        let mergedViaMethod = try JSONSerialization.jsonObject(
            with: Data(MermanSvgOptions(profile: .auto).optionsJson(merging: base).utf8)
        ) as? NSDictionary
        precondition(
            mergedViaMethod == [
                "version": 4,
                "svg": ["diagram_id": "preview", "profile": "auto"],
                "layout": ["container_width": 640],
                "site_config": ["theme": "neutral"],
            ] as NSDictionary,
            "Unexpected merged options JSON"
        )
        for (invalidBase, expectedError) in [
            ("[]", MermanSvgOptionsError.invalidBaseOptionsJson),
            ("{", MermanSvgOptionsError.invalidBaseOptionsJson),
            (#"{"version":3}"#, MermanSvgOptionsError.unsupportedOptionsVersion),
            (#"{"version":true}"#, MermanSvgOptionsError.unsupportedOptionsVersion),
            (#"{"svg":[]}"#, MermanSvgOptionsError.invalidOptionGroup("svg")),
            (#"{"draw_list":1}"#, MermanSvgOptionsError.invalidOptionGroup("draw_list")),
        ] {
            do {
                _ = try MermanSvgOptions.configured(
                    profile: .auto,
                    drawListExpandMarkers: true,
                    baseOptionsJson: invalidBase
                ).optionsJson()
                preconditionFailure("Expected error for baseOptionsJson \(invalidBase)")
            } catch let error as MermanSvgOptionsError {
                precondition(error == expectedError, "Unexpected error \(error) for \(invalidBase)")
            }
        }
    }
}
