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
        print("Swift SVG options tests passed")
    }
}
