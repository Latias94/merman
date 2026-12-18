use super::*;

#[test]
fn packet_render_model_renders_rows_and_ranges() {
    let model = PacketDiagramModel {
        title: Some("Packet".to_string()),
        acc_title: Some("Packet title".to_string()),
        acc_descr: Some("Packet description".to_string()),
        packet: vec![
            vec![
                PacketBlock {
                    start: 0.0,
                    end: 7.0,
                    bits: 8.0,
                    label: "header".to_string(),
                },
                PacketBlock {
                    start: 8.0,
                    end: 15.0,
                    bits: 8.0,
                    label: "payload".to_string(),
                },
            ],
            vec![PacketBlock {
                start: 16.0,
                end: 31.0,
                bits: 16.0,
                label: "footer".to_string(),
            }],
        ],
    };

    let rendered = render(RenderSemanticModel::Packet(model));

    for expected in [
        "Packet",
        "|    header     |    payload    |            footer             |",
    ] {
        assert!(
            rendered.contains(expected),
            "missing {expected}: {rendered}"
        );
    }
    assert!(!rendered.contains("bytes="));
}

#[test]
fn packet_parser_split_blocks_render_the_database_bit_counts() {
    let rendered = render_parsed(
        r#"packet
0-10: "test"
11-90: "multiple"
"#,
    );

    assert_eq!(
        rendered
            .lines()
            .filter(|line| line.starts_with('|'))
            .count(),
        3
    );
    for expected in [
        "test",
        "multiple",
        "11..31 (20 bits)",
        "32..63 (31 bits)",
        "64..90 (26 bits)",
    ] {
        assert!(
            rendered.contains(expected),
            "missing {expected}: {rendered}"
        );
    }
    assert!(!rendered.contains("bytes="));
}

#[test]
fn packet_labels_cannot_forge_following_block_boundaries() {
    let forged = PacketDiagramModel {
        packet: vec![vec![PacketBlock {
            start: 0.0,
            end: 7.0,
            bits: 8.0,
            label: "header (8 bits) | [8..15] payload".to_string(),
        }]],
        ..Default::default()
    };
    let split = PacketDiagramModel {
        packet: vec![vec![
            PacketBlock {
                start: 0.0,
                end: 7.0,
                bits: 8.0,
                label: "header".to_string(),
            },
            PacketBlock {
                start: 8.0,
                end: 15.0,
                bits: 8.0,
                label: "payload".to_string(),
            },
        ]],
        ..Default::default()
    };

    assert_ne!(
        render(RenderSemanticModel::Packet(forged)),
        render(RenderSemanticModel::Packet(split)),
        "length-framed packet labels must distinguish one authored block from two blocks"
    );

    let leading = PacketDiagramModel {
        packet: vec![vec![PacketBlock {
            start: 0.0,
            end: 7.0,
            bits: 8.0,
            label: " label".to_string(),
        }]],
        ..Default::default()
    };
    let trailing = PacketDiagramModel {
        packet: vec![vec![PacketBlock {
            start: 0.0,
            end: 7.0,
            bits: 8.0,
            label: "label ".to_string(),
        }]],
        ..Default::default()
    };
    assert_ne!(
        render(RenderSemanticModel::Packet(leading)),
        render(RenderSemanticModel::Packet(trailing)),
        "equal-length whitespace variants must remain distinguishable after wrapping"
    );
}
