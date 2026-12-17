use serde::de::{MapAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;
#[cfg(feature = "svg-runtime")]
use std::sync::Arc;
#[cfg(all(feature = "svg-runtime", feature = "layout-shoal-flat"))]
use std::sync::Mutex;

#[cfg(feature = "svg-runtime")]
#[derive(Debug, Default, Clone)]
pub(crate) struct GraphPlacement {
    pub(crate) adaptation: Option<crate::LayoutAdaptationObservation>,
    pub(crate) frame: Option<Arc<ShoalLayoutFrame>>,
}

/// Placement hints from a successful experimental Shoal preview.
///
/// Retain the frame within one diagram editing session and pass it to the next render of
/// that diagram. Geometry is measured again from the current model. An in-memory frame can
/// also transfer its reusable layout storage to the next render.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, try_from = "ShoalLayoutFrameWire")]
pub struct ShoalLayoutFrame {
    pub(crate) family: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) groups: Vec<String>,
    pub(crate) nodes: ShoalFrameNodes,
    #[cfg(all(feature = "svg-runtime", feature = "layout-shoal-flat"))]
    #[serde(skip)]
    pub(crate) scratch: Option<Arc<Mutex<Option<merman_layout_shoal::LayoutScratch>>>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ShoalLayoutFrameWire {
    family: String,
    #[serde(default)]
    groups: Vec<String>,
    nodes: ShoalFrameNodes,
}

impl TryFrom<ShoalLayoutFrameWire> for ShoalLayoutFrame {
    type Error = String;

    fn try_from(wire: ShoalLayoutFrameWire) -> Result<Self, Self::Error> {
        if wire.nodes.0.iter().any(|(_, node)| {
            node.parent
                .is_some_and(|parent| parent as usize >= wire.groups.len())
        }) {
            return Err("Shoal preview node parent is out of range".into());
        }
        if wire.groups.len() > 1 {
            let mut names = Vec::new();
            names
                .try_reserve_exact(wire.groups.len())
                .map_err(|error| error.to_string())?;
            names.extend(wire.groups.iter().map(String::as_str));
            names.sort_unstable();
            if names.windows(2).any(|pair| pair[0] == pair[1]) {
                return Err("duplicate Shoal preview group ID".into());
            }
        }
        Ok(Self {
            family: wire.family,
            groups: wire.groups,
            nodes: wire.nodes,
            #[cfg(all(feature = "svg-runtime", feature = "layout-shoal-flat"))]
            scratch: None,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ShoalFrameNodes(Vec<(String, ShoalFrameNode)>);

#[cfg_attr(
    not(feature = "all-diagrams"),
    allow(
        dead_code,
        reason = "Preview callers depend on the selected diagram families."
    )
)]
impl ShoalFrameNodes {
    pub(crate) fn from_entries(mut entries: Vec<(String, ShoalFrameNode)>) -> Option<Self> {
        entries.sort_unstable_by(|(left, _), (right, _)| left.cmp(right));
        if entries.windows(2).any(|pair| pair[0].0 == pair[1].0) {
            return None;
        }
        Some(Self(entries))
    }

    #[cfg(all(feature = "svg-runtime", feature = "layout-shoal-flat"))]
    pub(crate) fn len(&self) -> usize {
        self.0.len()
    }

    #[cfg(all(feature = "svg-runtime", feature = "layout-shoal-flat"))]
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    #[cfg(any(feature = "layout-shoal-flat", test))]
    pub(crate) fn get(&self, id: &str) -> Option<&ShoalFrameNode> {
        self.0
            .binary_search_by(|(key, _)| key.as_str().cmp(id))
            .ok()
            .map(|index| &self.0[index].1)
    }

    #[cfg(all(feature = "svg-runtime", feature = "layout-shoal-flat"))]
    pub(crate) fn values(&self) -> impl Iterator<Item = &ShoalFrameNode> {
        self.0.iter().map(|(_, node)| node)
    }
}

impl Serialize for ShoalFrameNodes {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_map(self.0.iter().map(|(id, node)| (id, node)))
    }
}

impl<'de> Deserialize<'de> for ShoalFrameNodes {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct NodesVisitor;

        impl<'de> Visitor<'de> for NodesVisitor {
            type Value = ShoalFrameNodes;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a map of Shoal preview nodes")
            }

            fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Self::Value, M::Error> {
                let mut entries = Vec::new();
                entries
                    .try_reserve_exact(map.size_hint().unwrap_or_default())
                    .map_err(serde::de::Error::custom)?;
                while let Some(entry) = map.next_entry()? {
                    entries.try_reserve(1).map_err(serde::de::Error::custom)?;
                    entries.push(entry);
                }
                ShoalFrameNodes::from_entries(entries)
                    .ok_or_else(|| serde::de::Error::custom("duplicate Shoal preview node ID"))
            }
        }

        deserializer.deserialize_map(NodesVisitor)
    }
}

impl fmt::Debug for ShoalLayoutFrame {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ShoalLayoutFrame")
            .field("family", &self.family)
            .field("groups", &self.groups)
            .field("nodes", &self.nodes)
            .finish()
    }
}

impl PartialEq for ShoalLayoutFrame {
    fn eq(&self, other: &Self) -> bool {
        self.family == other.family && self.groups == other.groups && self.nodes == other.nodes
    }
}

impl Eq for ShoalLayoutFrame {}

#[cfg(all(feature = "svg-runtime", feature = "layout-shoal-flat"))]
impl ShoalLayoutFrame {
    pub(crate) fn take_scratch(&self) -> Option<merman_layout_shoal::LayoutScratch> {
        // Concurrent replays of the same frame can always compute a fresh layout.
        self.scratch.as_ref()?.try_lock().ok()?.take()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ShoalFrameNode {
    pub(crate) parent: Option<u32>,
    pub(crate) rank: u32,
    #[serde(deserialize_with = "finite")]
    pub(crate) cross_key: f64,
    pub(crate) direction: FrameDirection,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) position: Option<ShoalFramePosition>,
}

impl Eq for ShoalFrameNode {}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ShoalFramePosition {
    #[serde(deserialize_with = "finite")]
    pub(crate) x: f64,
    #[serde(deserialize_with = "finite")]
    pub(crate) y: f64,
    #[serde(deserialize_with = "nonnegative")]
    pub(crate) width: f64,
    #[serde(deserialize_with = "nonnegative")]
    pub(crate) height: f64,
    pub(crate) component: FrameSignature,
    pub(crate) incident_signature: FrameSignature,
}

/// Each word is exactly representable by JSON consumers using JavaScript numbers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub(crate) struct FrameSignature([u32; 2]);

#[cfg(any(feature = "layout-shoal-flat", test))]
#[allow(dead_code, reason = "Used by Shoal position hints.")]
impl FrameSignature {
    pub(crate) fn from_bits(bits: u64) -> Self {
        Self([bits as u32, (bits >> 32) as u32])
    }

    pub(crate) fn bits(self) -> u64 {
        u64::from(self.0[0]) | (u64::from(self.0[1]) << 32)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum FrameDirection {
    Down,
    Up,
    Left,
    Right,
}

fn finite<'de, D: Deserializer<'de>>(deserializer: D) -> Result<f64, D::Error> {
    let value = f64::deserialize(deserializer)?;
    if value.is_finite() {
        Ok(value)
    } else {
        Err(serde::de::Error::custom(
            "expected finite placement geometry",
        ))
    }
}

fn nonnegative<'de, D: Deserializer<'de>>(deserializer: D) -> Result<f64, D::Error> {
    let value = finite(deserializer)?;
    if value >= 0.0 {
        Ok(value)
    } else {
        Err(serde::de::Error::custom(
            "expected nonnegative placement extent",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::{FrameDirection, FrameSignature, ShoalLayoutFrame};

    #[test]
    fn previous_frames_still_decode_and_signature_words_round_trip() {
        let frame: ShoalLayoutFrame = serde_json::from_str(
            r#"{"family":"flowchart","nodes":{"A":{"parent":null,"rank":0,"cross_key":20,"direction":"down"}}}"#,
        )
        .unwrap();
        assert!(frame.nodes.get("A").unwrap().position.is_none());

        let bits = 0xff00_ffff_f0ff_ffaf;
        let wire = serde_json::to_string(&FrameSignature::from_bits(bits)).unwrap();
        let words: [f64; 2] = serde_json::from_str(&wire).unwrap();
        assert!(words.into_iter().all(|word| word == f64::from(word as u32)));
        assert_eq!(
            serde_json::from_str::<FrameSignature>(&wire)
                .unwrap()
                .bits(),
            bits
        );
    }

    #[test]
    fn frame_directions_round_trip_the_existing_wire_names() {
        for (direction, json) in [
            (FrameDirection::Down, "\"down\""),
            (FrameDirection::Up, "\"up\""),
            (FrameDirection::Left, "\"left\""),
            (FrameDirection::Right, "\"right\""),
        ] {
            assert_eq!(serde_json::to_string(&direction).unwrap(), json);
            assert_eq!(
                serde_json::from_str::<FrameDirection>(json).unwrap(),
                direction
            );
        }
    }

    #[test]
    fn previous_frame_rejects_invalid_geometry_and_group_ordinals() {
        let valid = serde_json::json!({
            "family": "flowchart",
            "groups": ["G"],
            "nodes": {"A": {
                "parent": 0, "rank": 0, "cross_key": 20, "direction": "down",
                "position": {
                    "x": -1, "y": -1, "width": 0, "height": 0,
                    "component": [0, 0], "incident_signature": [0, 0]
                }
            }}
        });
        assert!(serde_json::from_value::<ShoalLayoutFrame>(valid.clone()).is_ok());
        for (path, replacement) in [
            ("/nodes/A/position/width", serde_json::json!(-1)),
            ("/nodes/A/position/height", serde_json::json!(-1)),
            ("/nodes/A/parent", serde_json::json!(1)),
            ("/groups", serde_json::json!(["G", "G"])),
        ] {
            let mut invalid = valid.clone();
            *invalid.pointer_mut(path).unwrap() = replacement;
            assert!(
                serde_json::from_value::<ShoalLayoutFrame>(invalid).is_err(),
                "{path}"
            );
        }
        for path in ["", "/nodes/A", "/nodes/A/position"] {
            let mut invalid = valid.clone();
            invalid.pointer_mut(path).unwrap()["unknown"] = serde_json::json!(true);
            assert!(
                serde_json::from_value::<ShoalLayoutFrame>(invalid).is_err(),
                "{path}"
            );
        }
    }
}
