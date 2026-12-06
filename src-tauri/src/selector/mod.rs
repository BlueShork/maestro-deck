// Copyright (c) 2026 Ethan Morisset
// SPDX-License-Identifier: BUSL-1.1

//! R-tree spatial index + selector ranking.

use rstar::{RTree, RTreeObject, AABB};
use serde::{Deserialize, Serialize};

use crate::hierarchy::{Bounds, UINode};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Selector {
    ResourceId { value: String },
    Text { value: String },
    ContentDesc { value: String },
    Point { x_pct: f32, y_pct: f32 },
}

#[derive(Debug, Clone)]
struct IndexedNode {
    node: UINode,
    bounds: Bounds,
}

impl RTreeObject for IndexedNode {
    type Envelope = AABB<[i32; 2]>;

    fn envelope(&self) -> Self::Envelope {
        AABB::from_corners(
            [self.bounds.left, self.bounds.top],
            [self.bounds.right, self.bounds.bottom],
        )
    }
}

#[derive(Debug, Default)]
pub struct SpatialIndex {
    tree: RTree<IndexedNode>,
    /// Optional viewport size for `Point` selector normalization.
    pub viewport: Option<(i32, i32)>,
}

impl SpatialIndex {
    pub fn build(root: &UINode) -> Self {
        let mut entries: Vec<IndexedNode> = Vec::new();
        collect(root, &mut entries);
        Self {
            tree: RTree::bulk_load(entries),
            viewport: None,
        }
    }

    pub fn with_viewport(mut self, w: i32, h: i32) -> Self {
        self.viewport = Some((w, h));
        self
    }

    /// Returns the most relevant node whose bounds contain (x, y). Prefer
    /// nodes with a usable selector (text / resource-id / content-desc /
    /// clickable) picking the smallest among those; otherwise fall back to
    /// the raw smallest-area containing node.
    pub fn find_at(&self, x: i32, y: i32) -> Option<UINode> {
        let pt = AABB::from_point([x, y]);
        let mut best_targetable: Option<&IndexedNode> = None;
        let mut best_any: Option<&IndexedNode> = None;
        for candidate in self.tree.locate_in_envelope_intersecting(pt) {
            if !candidate.bounds.contains(x, y) {
                continue;
            }
            best_any = Some(match best_any {
                None => candidate,
                Some(prev) if candidate.bounds.area() < prev.bounds.area() => candidate,
                Some(prev) => prev,
            });
            if is_targetable(&candidate.node) {
                best_targetable = Some(match best_targetable {
                    None => candidate,
                    Some(prev) if candidate.bounds.area() < prev.bounds.area() => candidate,
                    Some(prev) => prev,
                });
            }
        }
        best_targetable.or(best_any).map(|c| c.node.clone())
    }
}

fn is_targetable(n: &UINode) -> bool {
    n.text.as_deref().is_some_and(|t| !t.is_empty())
        || n.resource_id.as_deref().is_some_and(|r| !r.is_empty())
        || n.content_desc.as_deref().is_some_and(|d| !d.is_empty())
        || n.clickable
}

fn collect(node: &UINode, out: &mut Vec<IndexedNode>) {
    out.push(IndexedNode {
        node: UINode {
            a11y: Default::default(),
            children: Vec::new(),
            ..node.clone()
        },
        bounds: node.bounds,
    });
    for child in &node.children {
        collect(child, out);
    }
}

/// Suggest selectors for a node, ordered by robustness:
/// resource-id > text > content-desc > point fallback.
pub fn suggest_selectors(node: &UINode) -> Vec<Selector> {
    suggest_selectors_with_viewport(node, None)
}

pub fn suggest_selectors_with_viewport(
    node: &UINode,
    viewport: Option<(i32, i32)>,
) -> Vec<Selector> {
    let mut out: Vec<Selector> = Vec::new();

    if let Some(rid) = node.resource_id.as_ref().filter(|s| !s.is_empty()) {
        out.push(Selector::ResourceId { value: rid.clone() });
    }
    if let Some(text) = node.text.as_ref().filter(|s| !s.is_empty()) {
        out.push(Selector::Text {
            value: text.clone(),
        });
    }
    if let Some(desc) = node.content_desc.as_ref().filter(|s| !s.is_empty()) {
        out.push(Selector::ContentDesc {
            value: desc.clone(),
        });
    }

    let (w, h) = viewport.unwrap_or((
        // fall back to bounds extent for normalization (works for any concrete value)
        node.bounds.right.max(1),
        node.bounds.bottom.max(1),
    ));
    let cx = (node.bounds.left + node.bounds.right) / 2;
    let cy = (node.bounds.top + node.bounds.bottom) / 2;
    let xp = ((cx as f32 / w as f32) * 100.0).clamp(0.0, 100.0);
    let yp = ((cy as f32 / h as f32) * 100.0).clamp(0.0, 100.0);
    out.push(Selector::Point {
        x_pct: xp,
        y_pct: yp,
    });

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hierarchy::parse_xml;

    const SETTINGS_DUMP: &str = include_str!("../../tests/fixtures/settings_dump.xml");

    fn fixture_root() -> UINode {
        parse_xml(SETTINGS_DUMP).unwrap().root.unwrap()
    }

    #[test]
    fn ranks_resource_id_first() {
        let node = UINode {
            id: "x".into(),
            resource_id: Some("com.x:id/btn".into()),
            text: Some("Hello".into()),
            content_desc: Some("desc".into()),
            class_name: "Button".into(),
            package: "p".into(),
            bounds: Bounds {
                left: 0,
                top: 0,
                right: 100,
                bottom: 100,
            },
            clickable: true,
            enabled: true,
            focused: false,
            a11y: Default::default(),
            children: vec![],
        };
        let s = suggest_selectors(&node);
        assert!(matches!(s[0], Selector::ResourceId { .. }));
        assert!(matches!(s[1], Selector::Text { .. }));
        assert!(matches!(s[2], Selector::ContentDesc { .. }));
        assert!(matches!(s[3], Selector::Point { .. }));
    }

    #[test]
    fn skips_missing_attrs() {
        let node = UINode {
            id: "x".into(),
            resource_id: None,
            text: None,
            content_desc: Some("only-desc".into()),
            class_name: "View".into(),
            package: "p".into(),
            bounds: Bounds {
                left: 0,
                top: 0,
                right: 50,
                bottom: 50,
            },
            clickable: false,
            enabled: true,
            focused: false,
            a11y: Default::default(),
            children: vec![],
        };
        let s = suggest_selectors(&node);
        assert_eq!(s.len(), 2);
        assert!(matches!(s[0], Selector::ContentDesc { .. }));
        assert!(matches!(s[1], Selector::Point { .. }));
    }

    #[test]
    fn point_fallback_uses_viewport() {
        let node = UINode {
            id: "x".into(),
            resource_id: None,
            text: None,
            content_desc: None,
            class_name: "View".into(),
            package: "p".into(),
            bounds: Bounds {
                left: 100,
                top: 100,
                right: 300,
                bottom: 300,
            },
            clickable: false,
            enabled: true,
            focused: false,
            a11y: Default::default(),
            children: vec![],
        };
        let s = suggest_selectors_with_viewport(&node, Some((400, 400)));
        match &s[0] {
            Selector::Point { x_pct, y_pct } => {
                assert!((*x_pct - 50.0).abs() < 0.1);
                assert!((*y_pct - 50.0).abs() < 0.1);
            }
            other => panic!("expected Point, got {other:?}"),
        }
    }

    #[test]
    fn rtree_finds_smallest_containing() {
        let root = fixture_root();
        let idx = SpatialIndex::build(&root);
        // Center of the "Wi-Fi" text bounds [120,340][800,400] = (460, 370)
        let hit = idx.find_at(460, 370).expect("hit");
        assert_eq!(hit.text.as_deref(), Some("Wi-Fi"));
    }

    #[test]
    fn rtree_returns_none_outside() {
        let root = fixture_root();
        let idx = SpatialIndex::build(&root);
        assert!(idx.find_at(99999, 99999).is_none());
    }

    fn synthetic_node(id: usize, bounds: Bounds, targetable: bool) -> UINode {
        UINode {
            id: format!("n{id}"),
            resource_id: targetable.then(|| format!("com.x:id/n{id}")),
            text: None,
            content_desc: None,
            class_name: "View".into(),
            package: "p".into(),
            bounds,
            clickable: false,
            enabled: true,
            focused: false,
            a11y: Default::default(),
            children: vec![],
        }
    }

    /// Deterministic xorshift so the test is reproducible without a rand dep.
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
        fn range(&mut self, lo: i32, hi: i32) -> i32 {
            lo + (self.next() % (hi - lo) as u64) as i32
        }
    }

    /// Reference implementation: linear scan with the same ranking rules.
    fn brute_force(nodes: &[UINode], x: i32, y: i32) -> Option<(i64, bool)> {
        let hits: Vec<&UINode> = nodes.iter().filter(|n| n.bounds.contains(x, y)).collect();
        let targetable = hits
            .iter()
            .filter(|n| is_targetable(n))
            .map(|n| n.bounds.area())
            .min();
        match targetable {
            Some(area) => Some((area, true)),
            None => hits
                .iter()
                .map(|n| n.bounds.area())
                .min()
                .map(|a| (a, false)),
        }
    }

    /// Large, deeply bulk-loaded tree (many R-tree levels) must give the same
    /// answer as a linear scan for every probe, including edge pixels.
    #[test]
    fn rtree_matches_linear_scan_on_large_tree() {
        let mut rng = Rng(0x5eed_1234_abcd_0001);
        let mut flat = Vec::new();
        for i in 0..2000 {
            let left = rng.range(0, 1080);
            let top = rng.range(0, 2400);
            let right = left + rng.range(0, 400);
            let bottom = top + rng.range(0, 400);
            let b = Bounds {
                left,
                top,
                right,
                bottom,
            };
            flat.push(synthetic_node(i, b, rng.next() % 3 == 0));
        }
        let mut root = synthetic_node(
            usize::MAX,
            Bounds {
                left: 0,
                top: 0,
                right: 1480,
                bottom: 2800,
            },
            false,
        );
        root.children = flat.clone();
        flat.push(UINode {
            children: vec![],
            ..root.clone()
        });
        let idx = SpatialIndex::build(&root);

        let mut probes: Vec<(i32, i32)> = (0..3000)
            .map(|_| (rng.range(-10, 1500), rng.range(-10, 2820)))
            .collect();
        // Every node's corners: left/top are inside, right/bottom are outside.
        for n in flat.iter().take(300) {
            let b = n.bounds;
            probes.extend([
                (b.left, b.top),
                (b.right, b.bottom),
                (b.right - 1, b.bottom - 1),
            ]);
        }

        for (x, y) in probes {
            let got = idx.find_at(x, y).map(|n| {
                assert!(
                    n.bounds.contains(x, y),
                    "hit at ({x},{y}) does not contain the point"
                );
                (n.bounds.area(), is_targetable(&n))
            });
            assert_eq!(got, brute_force(&flat, x, y), "mismatch at ({x},{y})");
        }
    }

    #[test]
    fn rtree_edges_are_half_open() {
        let mut root = synthetic_node(
            0,
            Bounds {
                left: 0,
                top: 0,
                right: 200,
                bottom: 200,
            },
            false,
        );
        root.children = vec![synthetic_node(
            1,
            Bounds {
                left: 50,
                top: 50,
                right: 100,
                bottom: 100,
            },
            true,
        )];
        let idx = SpatialIndex::build(&root);
        assert_eq!(idx.find_at(50, 50).unwrap().id, "n1");
        assert_eq!(idx.find_at(99, 99).unwrap().id, "n1");
        assert_eq!(idx.find_at(100, 100).unwrap().id, "n0");
        assert_eq!(idx.find_at(100, 60).unwrap().id, "n0");
        assert!(idx.find_at(200, 200).is_none());
    }

    #[test]
    fn rtree_ignores_zero_area_nodes() {
        let mut root = synthetic_node(
            0,
            Bounds {
                left: 0,
                top: 0,
                right: 100,
                bottom: 100,
            },
            false,
        );
        root.children = vec![synthetic_node(
            1,
            Bounds {
                left: 10,
                top: 10,
                right: 10,
                bottom: 10,
            },
            true,
        )];
        let idx = SpatialIndex::build(&root);
        assert_eq!(idx.find_at(10, 10).unwrap().id, "n0");
    }

    #[test]
    fn rtree_on_empty_tree_returns_none() {
        assert!(SpatialIndex::default().find_at(0, 0).is_none());
    }

    #[test]
    fn rtree_finds_battery_entry() {
        let root = fixture_root();
        let idx = SpatialIndex::build(&root);
        // Center of "87%" summary [120,810][800,870] = (460, 840)
        let hit = idx.find_at(460, 840).expect("hit");
        assert_eq!(hit.text.as_deref(), Some("87%"));
    }
}
