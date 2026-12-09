// Copyright (c) 2026 Ethan Morisset
// SPDX-License-Identifier: BUSL-1.1

//! Parse the iOS XCTest `/viewHierarchy` JSON (`AXElement` tree) into the
//! shared `HierarchyTree`/`UINode`, matching Maestro's IOSDriver field mapping.

use serde::Deserialize;

use super::{A11yAttrs, Bounds, HierarchyTree, UINode};
use crate::error::{AppError, AppResult};

#[derive(Debug, Deserialize)]
struct AxFrame {
    #[serde(rename = "X", default)]
    x: f64,
    #[serde(rename = "Y", default)]
    y: f64,
    #[serde(rename = "Width", default)]
    w: f64,
    #[serde(rename = "Height", default)]
    h: f64,
}

#[derive(Debug, Deserialize)]
struct AxElement {
    #[serde(default)]
    identifier: Option<String>,
    #[serde(default)]
    frame: Option<AxFrame>,
    #[serde(default)]
    value: Option<String>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    label: Option<String>,
    #[serde(rename = "elementType", default)]
    element_type: i64,
    #[serde(default)]
    enabled: Option<bool>,
    #[serde(rename = "hasFocus", default)]
    has_focus: Option<bool>,
    #[serde(default)]
    selected: Option<bool>,
    #[serde(rename = "placeholderValue", default)]
    placeholder_value: Option<String>,
    #[serde(default)]
    children: Vec<AxElement>,
}

/// XCUIElement.ElementType raw values (subset) considered tappable.
/// Heuristic for `clickable`, since iOS has no clickable flag.
///
/// Text-input types (45 searchField, 49 textField, 50 secureTextField,
/// 52 textView) are included: an EMPTY input exposes no label/value/id at
/// all (verified against a live RN sheet), so without the clickable flag it
/// carries zero signal and downstream consumers (Billy's compacted
/// get_screen) prune it — making form fields invisible to the agent.
///
/// Raw values come from `XCUIElementType` in XCUIAutomation's
/// `XCUIElementTypes.h`: 40 switch, 41 toggle and 42 link are tappable too.
fn is_interactive(element_type: i64) -> bool {
    matches!(
        element_type,
        9 | 10 | 12 | 13 | 33 | 34 | 35 | 40 | 41 | 42 | 45 | 49 | 50 | 52 | 53 | 56 | 58
    )
}

/// Element types whose `value` is an on/off state ("1" / "0").
fn is_toggle_type(element_type: i64) -> bool {
    matches!(element_type, 10 | 12 | 40 | 41)
}

/// Human-readable class name for a subset of XCUIElement.ElementType values
/// (raw values from `XCUIElementTypes.h`).
fn element_type_name(t: i64) -> &'static str {
    match t {
        0 => "Any",
        1 => "Other",
        2 => "Application",
        9 => "Button",
        10 => "RadioButton",
        12 => "CheckBox",
        33 => "Slider",
        37 => "SegmentedControl",
        40 => "Switch",
        41 => "Toggle",
        42 => "Link",
        43 => "Image",
        44 => "Icon",
        45 => "SearchField",
        48 => "StaticText",
        49 => "TextField",
        50 => "SecureTextField",
        52 => "TextView",
        56 => "MenuBarItem",
        75 => "Cell",
        _ => "Element",
    }
}

fn non_empty(s: Option<String>) -> Option<String> {
    s.filter(|v| !v.is_empty())
}

fn convert(node: AxElement, next_index: &mut usize, screen: Option<(i32, i32)>) -> UINode {
    let f = node.frame.unwrap_or(AxFrame {
        x: 0.0,
        y: 0.0,
        w: 0.0,
        h: 0.0,
    });
    let mut bounds = Bounds {
        left: f.x.round() as i32,
        top: f.y.round() as i32,
        right: (f.x + f.w).round() as i32,
        bottom: (f.y + f.h).round() as i32,
    };
    // iOS AXElement frames are in POINTS and scrollable content reports frames
    // far larger than the visible screen (e.g. 402x4568 vs a 402x874 screen).
    // Clamp to the screen so off-screen content doesn't inflate the overlay's
    // coordinate space (hierarchyDims) and throw off alignment; the overlay
    // then draws only the visible portion.
    if let Some((sw, sh)) = screen {
        bounds.left = bounds.left.clamp(0, sw);
        bounds.top = bounds.top.clamp(0, sh);
        bounds.right = bounds.right.clamp(0, sw);
        bounds.bottom = bounds.bottom.clamp(0, sh);
    }
    let id = next_index.to_string();
    *next_index += 1;

    // Visible text per Maestro IOSDriver semantics: title, else value.
    // Accessibility attributes, read before `value` is moved: for toggles the
    // value is the on/off state ("1"/"0"), not text.
    let toggle = is_toggle_type(node.element_type);
    let a11y = A11yAttrs {
        checkable: toggle.then_some(true),
        checked: if toggle {
            node.value.as_deref().and_then(|v| match v {
                "1" | "true" | "on" => Some(true),
                "0" | "false" | "off" => Some(false),
                _ => None,
            })
        } else {
            None
        },
        selected: node.selected,
        hint_text: non_empty(node.placeholder_value),
        ..Default::default()
    };
    let value = if toggle { None } else { node.value };
    let visible = non_empty(node.title).or_else(|| non_empty(value));
    let label = non_empty(node.label);
    // Cross-platform portability: on iOS the visible text usually lives only in
    // the accessibility `label` (title/value are empty). Maestro's `text:`
    // matcher checks text ∪ hintText ∪ accessibilityText on BOTH platforms, so
    // folding the label into `text` makes the suggested `text:` selector match
    // on Android too (where the same string is the element's `text`). A test
    // authored on one platform then runs on the other. Keep `label` as a
    // separate accessibilityText selector only when it wasn't promoted to text.
    let text = visible.clone().or_else(|| label.clone());
    let content_desc = if visible.is_some() { label } else { None };

    let children = node
        .children
        .into_iter()
        .map(|c| convert(c, next_index, screen))
        .collect();

    UINode {
        id,
        resource_id: non_empty(node.identifier),
        text,
        content_desc,
        class_name: element_type_name(node.element_type).to_string(),
        package: String::new(),
        bounds,
        clickable: node.enabled.unwrap_or(true) && is_interactive(node.element_type),
        enabled: node.enabled.unwrap_or(true),
        focused: node.has_focus.unwrap_or(false),
        a11y,
        children,
    }
}

/// XCUIElementType raw values used by the landscape fix-up.
const APPLICATION: i64 = 2;
const STATUS_BAR: i64 = 25;

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() <= b.abs() * 0.01 + 1.0
}

/// The first Application element with a real frame (breadth-first).
fn application_frame(root: &AxElement) -> Option<(f64, f64)> {
    let mut queue = std::collections::VecDeque::from([root]);
    while let Some(n) = queue.pop_front() {
        if n.element_type == APPLICATION {
            if let Some(f) = &n.frame {
                if f.w > 0.0 && f.h > 0.0 {
                    return Some((f.w, f.h));
                }
            }
        }
        queue.extend(n.children.iter());
    }
    None
}

/// A subtree reported in native portrait space inside a landscape app of
/// `w` x `h`: a full-screen portrait window, or the vertical status bar.
fn is_portrait_native(n: &AxElement, w: f64, h: f64) -> bool {
    let Some(f) = &n.frame else { return false };
    let full_window = near(f.x, 0.0) && near(f.y, 0.0) && near(f.w, h) && near(f.h, w);
    let status_bar = n.element_type == STATUS_BAR && near(f.h, w) && f.w < h / 4.0;
    full_window || status_bar
}

fn find_portrait_status_bar(n: &AxElement, w: f64, h: f64) -> Option<&AxFrame> {
    if n.element_type == STATUS_BAR && is_portrait_native(n, w, h) {
        return n.frame.as_ref();
    }
    n.children
        .iter()
        .find_map(|c| find_portrait_status_bar(c, w, h))
}

/// Rotates a portrait frame into the `w` x `h` landscape screen. The status bar
/// is the landscape TOP edge: on the portrait right edge (`top_is_right`), the
/// portrait x axis runs bottom-up in landscape, otherwise top-down.
fn rotate_subtree(n: &mut AxElement, w: f64, h: f64, top_is_right: bool) {
    if let Some(f) = n.frame.as_mut() {
        if f.w > 0.0 || f.h > 0.0 {
            let (x, y, fw, fh) = (f.x, f.y, f.w, f.h);
            if top_is_right {
                f.x = y;
                f.y = h - (x + fw);
            } else {
                f.x = w - (y + fh);
                f.y = x;
            }
            f.w = fh;
            f.h = fw;
        }
    }
    for c in &mut n.children {
        rotate_subtree(c, w, h, top_is_right);
    }
}

fn rotate_where_portrait(n: &mut AxElement, w: f64, h: f64, top_is_right: bool) -> bool {
    if is_portrait_native(n, w, h) {
        rotate_subtree(n, w, h, top_is_right);
        return true;
    }
    let mut any = false;
    for c in &mut n.children {
        any |= rotate_where_portrait(c, w, h, top_is_right);
    }
    any
}

/// On an iPad home screen in landscape, XCTest reports the Application frame
/// in landscape but SpringBoard's windows and status bar in native portrait,
/// so the inspector drew every box rotated. Rotates those subtrees into the
/// landscape screen space; an app whose frames are already landscape is left
/// alone. Returns `Some(())` when anything was rotated.
fn rotate_portrait_native_subtrees(root: &mut AxElement) -> Option<()> {
    let (w, h) = application_frame(root)?;
    if w <= h {
        return None;
    }
    // Default (no status bar in the tree): the orientation seen on the farm.
    let top_is_right =
        find_portrait_status_bar(root, w, h).map_or(true, |f| f.x + f.w / 2.0 > h / 2.0);
    rotate_where_portrait(root, w, h, top_is_right).then_some(())
}

/// v2.5.1 wraps the tree as `{ "depth": N, "axElement": { … } }`. `axElement`
/// is required, so this only deserializes the wrapped shape (a bare AXElement
/// has no `axElement` key and falls through to the legacy path below).
#[derive(Debug, Deserialize)]
struct ViewHierarchyResponse {
    #[serde(rename = "axElement")]
    ax_element: AxElement,
}

/// Parse the `/viewHierarchy` JSON. The runner may prefix log lines, so we
/// locate the first `{` like `parse_maestro_json` does.
/// Parse the `/viewHierarchy` JSON. The runner may prefix log lines, so we
/// locate the first `{` like `parse_maestro_json` does. `screen` is the device
/// size in POINTS (from `/deviceInfo`); when provided, element frames are
/// clamped to it so off-screen scroll content doesn't inflate the coordinate
/// space the UI overlay scales against.
pub fn parse_ios_axelement(raw: &str, screen: Option<(i32, i32)>) -> AppResult<HierarchyTree> {
    let start = raw
        .find('{')
        .ok_or_else(|| AppError::HierarchyParse("no JSON object in viewHierarchy output".into()))?;
    let json = &raw[start..];
    // Prefer the v2.5.1 wrapper `{depth, axElement}`; fall back to a bare
    // AXElement for older runners. AXElement fields all default, so the wrapper
    // would otherwise silently parse into an empty root (0 targetable nodes).
    let root: AxElement = match serde_json::from_str::<ViewHierarchyResponse>(json) {
        Ok(resp) => resp.ax_element,
        Err(_) => serde_json::from_str(json)
            .map_err(|e| AppError::HierarchyParse(format!("AXElement parse error: {e}")))?,
    };
    let mut root = root;
    let screen = rotate_portrait_native_subtrees(&mut root).map_or(screen, |_| {
        // The tree is now in landscape space: a portrait screen size (e.g. a
        // registry value) would clamp it, so match the screen to it.
        screen.map(|(w, h)| if w < h { (h, w) } else { (w, h) })
    });
    let mut next_index = 0usize;
    Ok(HierarchyTree {
        root: Some(convert(root, &mut next_index, screen)),
        xml_raw: raw.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hierarchy::walk;

    const FIXTURE: &str = include_str!("../../tests/fixtures/ios_hierarchy.json");

    /// An EMPTY text field exposes no label/value/identifier at all (verified
    /// against a live RN login sheet). The clickable flag from its element
    /// type is then its only signal — without it, compaction-style consumers
    /// prune the field and form inputs become invisible.
    #[test]
    fn empty_text_inputs_are_clickable() {
        let json = r#"{"axElement":{"elementType":4,"frame":{"X":0,"Y":0,"Width":402,"Height":874},"children":[
            {"elementType":49,"frame":{"X":34,"Y":545,"Width":334,"Height":24}},
            {"elementType":50,"frame":{"X":34,"Y":604,"Width":334,"Height":22}}
        ]}}"#;
        let tree = parse_ios_axelement(json, None).expect("parse");
        let root = tree.root.as_ref().expect("root");
        assert_eq!(root.children.len(), 2);
        let field = &root.children[0];
        assert_eq!(field.class_name, "TextField");
        assert_eq!(field.text, None);
        assert_eq!(field.resource_id, None);
        assert!(field.clickable, "empty TextField (49) must be clickable");
        let secure = &root.children[1];
        assert_eq!(secure.class_name, "SecureTextField");
        assert!(
            secure.clickable,
            "empty SecureTextField (50) must be clickable"
        );
    }

    #[test]
    fn maps_axelement_fields_to_uinode() {
        let tree = parse_ios_axelement(FIXTURE, None).expect("parse");
        let root = tree.root.as_ref().expect("root");
        assert_eq!(root.bounds.right, 393);
        assert_eq!(root.bounds.bottom, 852);
        assert_eq!(root.children.len(), 2);

        let mut login = None;
        let mut welcome = None;
        walk(root, &mut |n| {
            if n.resource_id.as_deref() == Some("login_button") {
                login = Some(n.clone());
            }
            if n.text.as_deref() == Some("Welcome") {
                welcome = Some(n.clone());
            }
        });

        let login = login.expect("login node");
        assert_eq!(login.resource_id.as_deref(), Some("login_button"));
        // title/value empty + label "Log in" → label folds into `text` (portable
        // `text:` selector), and is not also surfaced as accessibilityText.
        assert_eq!(login.text.as_deref(), Some("Log in"));
        assert_eq!(login.content_desc, None);
        assert_eq!(login.bounds.left, 20);
        assert_eq!(login.bounds.right, 373);
        assert!(login.enabled);
        // elementType 9 (Button) is interactive → clickable.
        assert!(login.clickable);

        let welcome = welcome.expect("welcome node");
        assert_eq!(welcome.text.as_deref(), Some("Welcome"));
        assert_eq!(welcome.class_name, "StaticText");
        // elementType 48 (StaticText) is not interactive → not clickable.
        assert!(!welcome.clickable);
    }

    #[test]
    fn unwraps_v251_depth_axelement_envelope() {
        // v2.5.1 wraps the tree in `{depth, axElement}`; the real content must
        // be unwrapped, not parsed as a (defaulted, empty) AXElement.
        let json = r#"{"depth":24,"axElement":{"identifier":"root","frame":{"X":0,"Y":0,"Width":100,"Height":200},"elementType":0,"children":[{"identifier":"btn","frame":{"X":0,"Y":0,"Width":50,"Height":20},"title":"Go","elementType":9,"enabled":true,"children":[]}]}}"#;
        let tree = parse_ios_axelement(json, None).expect("parse");
        let root = tree.root.expect("root");
        assert_eq!(root.bounds.right, 100);
        assert_eq!(root.children.len(), 1);
        assert_eq!(root.children[0].text.as_deref(), Some("Go"));
    }

    #[test]
    fn accessibility_label_folds_into_text_for_portability() {
        // Pure label element (no title/value): label becomes `text` so the
        // suggested selector is the cross-platform `text:`, not iOS-only
        // accessibilityText. No separate content_desc is emitted.
        let json = r#"{"identifier":"","title":"","value":"","label":"Gallery","elementType":48,"children":[]}"#;
        let n = parse_ios_axelement(json, None)
            .expect("parse")
            .root
            .unwrap();
        assert_eq!(n.text.as_deref(), Some("Gallery"));
        assert_eq!(n.content_desc, None);

        // When visible text exists, the label stays as a separate
        // accessibilityText selector.
        let json2 = r#"{"identifier":"","title":"Submit","value":"","label":"Submit button","elementType":9,"children":[]}"#;
        let n2 = parse_ios_axelement(json2, None)
            .expect("parse")
            .root
            .unwrap();
        assert_eq!(n2.text.as_deref(), Some("Submit"));
        assert_eq!(n2.content_desc.as_deref(), Some("Submit button"));
    }

    #[test]
    fn element_types_match_xcuielementtype_raw_values() {
        assert_eq!(element_type_name(33), "Slider");
        assert_eq!(element_type_name(40), "Switch");
        assert_eq!(element_type_name(42), "Link");
        assert_eq!(element_type_name(43), "Image");
        assert_eq!(element_type_name(56), "MenuBarItem");
        assert!(is_interactive(40) && is_interactive(41) && is_interactive(42));
    }

    #[test]
    fn switch_value_becomes_checked_state_not_text() {
        let json = r#"{"elementType":40,"label":"Wi-Fi","value":"1","enabled":true,"children":[]}"#;
        let root = parse_ios_axelement(json, None).unwrap().root.unwrap();
        assert_eq!(root.class_name, "Switch");
        assert!(root.clickable);
        assert_eq!(root.a11y.checkable, Some(true));
        assert_eq!(root.a11y.checked, Some(true));
        assert_eq!(root.text.as_deref(), Some("Wi-Fi"));
    }

    #[test]
    fn keeps_placeholder_and_selected() {
        let json =
            r#"{"elementType":49,"placeholderValue":"E-mail","selected":true,"children":[]}"#;
        let root = parse_ios_axelement(json, None).unwrap().root.unwrap();
        assert_eq!(root.a11y.hint_text.as_deref(), Some("E-mail"));
        assert_eq!(root.a11y.selected, Some(true));
        assert_eq!(root.a11y.checkable, None);
    }

    #[test]
    fn clamps_offscreen_frames_to_screen() {
        // A scroll container reports a frame far taller than the screen; with a
        // 402x874 screen it must be clamped so it doesn't inflate hierarchyDims.
        let json = r#"{"identifier":"scroll","frame":{"X":0,"Y":0,"Width":402,"Height":4568},"elementType":0,"children":[]}"#;
        let tree = parse_ios_axelement(json, Some((402, 874))).expect("parse");
        let root = tree.root.expect("root");
        assert_eq!(root.bounds.right, 402);
        assert_eq!(root.bounds.bottom, 874);
    }

    #[test]
    fn text_falls_back_to_value_when_title_empty() {
        let json = r#"{"identifier":"f","frame":{"X":0,"Y":0,"Width":10,"Height":10},
            "title":"","value":"typed","label":"","elementType":49,"enabled":true,"children":[]}"#;
        let tree = parse_ios_axelement(json, None).expect("parse");
        assert_eq!(tree.root.unwrap().text.as_deref(), Some("typed"));
    }

    fn find<'a>(node: &'a UINode, text: &str) -> Vec<&'a UINode> {
        let mut out = Vec::new();
        let hit = [&node.text, &node.content_desc, &node.resource_id]
            .iter()
            .any(|v| v.as_deref() == Some(text));
        if hit {
            out.push(node);
        }
        for c in &node.children {
            out.extend(find(c, text));
        }
        out
    }

    fn sized(nodes: Vec<&UINode>) -> &UINode {
        nodes
            .into_iter()
            .find(|n| n.bounds.right > n.bounds.left)
            .expect("a node with a non-empty frame")
    }

    const IPAD_LANDSCAPE: &str =
        include_str!("../../tests/fixtures/ios_ipad_landscape_springboard.json");

    /// iPad Air 11" home screen in landscape (1180x820 pt): XCTest reports the
    /// Application frame in landscape but every SpringBoard window and the
    /// status bar in native portrait (820x1180). Captured from a farm iPad.
    #[test]
    fn ipad_landscape_springboard_is_rotated_into_screen_space() {
        let tree = parse_ios_axelement(IPAD_LANDSCAPE, Some((1180, 820))).expect("parse");
        let root = tree.root.as_ref().expect("root");

        // Portrait (650,144 96x72) → landscape top-left of the home grid.
        let clock = sized(find(root, "Clock"));
        assert_eq!(
            (
                clock.bounds.left,
                clock.bounds.top,
                clock.bounds.right,
                clock.bounds.bottom
            ),
            (144, 74, 216, 170)
        );
        // Portrait Y=964 → landscape top-right.
        let phone = sized(find(root, "Phone"));
        assert_eq!((phone.bounds.left, phone.bounds.top), (964, 74));
        // Dock icon: portrait (27.5,196 68x68) → landscape bottom-left.
        let messages = sized(find(root, "Messages"));
        assert_eq!(
            (
                messages.bounds.left,
                messages.bounds.top,
                messages.bounds.right,
                messages.bounds.bottom
            ),
            (196, 725, 264, 793)
        );
        // Status bar clock sits at the top-left of the landscape screen.
        let time = find(root, "1:37\u{202f}PM")
            .into_iter()
            .find(|n| n.class_name == "StaticText")
            .expect("status bar time");
        assert!(
            time.bounds.top < 20 && time.bounds.left < 80,
            "{:?}",
            time.bounds
        );
        // The home grid now spans the whole landscape screen.
        let grid = sized(find(root, "Home screen icons"));
        assert_eq!(
            (
                grid.bounds.left,
                grid.bounds.top,
                grid.bounds.right,
                grid.bounds.bottom
            ),
            (0, 0, 1180, 820)
        );
    }

    /// The farm agent scales frames to video pixels (x2): same rotation.
    #[test]
    fn ipad_landscape_rotation_works_in_pixels() {
        let json = r#"{"axElement":{"elementType":0,"frame":{"X":0,"Y":0,"Width":0,"Height":0},"children":[
            {"elementType":2,"frame":{"X":0,"Y":0,"Width":2360,"Height":1640},"children":[
                {"elementType":4,"frame":{"X":0,"Y":0,"Width":1640,"Height":2360},"children":[
                    {"elementType":44,"label":"Clock","frame":{"X":1300,"Y":288,"Width":192,"Height":144}}]}]},
            {"elementType":0,"frame":{"X":0,"Y":0,"Width":0,"Height":0},"children":[
                {"elementType":25,"frame":{"X":1576,"Y":0,"Width":64,"Height":2360}}]}]}}"#;
        let tree = parse_ios_axelement(json, Some((2360, 1640))).expect("parse");
        let clock = sized(find(tree.root.as_ref().unwrap(), "Clock"));
        assert_eq!(
            (
                clock.bounds.left,
                clock.bounds.top,
                clock.bounds.right,
                clock.bounds.bottom
            ),
            (288, 148, 432, 340)
        );
    }

    /// Status bar on the LEFT portrait edge: the device is turned the other
    /// way, so the rotation goes the other way too.
    #[test]
    fn ipad_landscape_other_direction_follows_the_status_bar() {
        let json = r#"{"axElement":{"elementType":0,"frame":{"X":0,"Y":0,"Width":0,"Height":0},"children":[
            {"elementType":2,"frame":{"X":0,"Y":0,"Width":1180,"Height":820},"children":[
                {"elementType":4,"frame":{"X":0,"Y":0,"Width":820,"Height":1180},"children":[
                    {"elementType":44,"label":"Clock","frame":{"X":74,"Y":964,"Width":96,"Height":72}}]}]},
            {"elementType":0,"frame":{"X":0,"Y":0,"Width":0,"Height":0},"children":[
                {"elementType":25,"frame":{"X":0,"Y":0,"Width":32,"Height":1180}}]}]}}"#;
        let tree = parse_ios_axelement(json, Some((1180, 820))).expect("parse");
        let clock = sized(find(tree.root.as_ref().unwrap(), "Clock"));
        // x' = W - (y + h) = 1180 - 1036 = 144, y' = x = 74.
        assert_eq!(
            (
                clock.bounds.left,
                clock.bounds.top,
                clock.bounds.right,
                clock.bounds.bottom
            ),
            (144, 74, 216, 170)
        );
    }

    /// A landscape app whose own windows are already landscape: untouched.
    #[test]
    fn landscape_app_with_landscape_windows_is_untouched() {
        let json = r#"{"axElement":{"elementType":2,"frame":{"X":0,"Y":0,"Width":1180,"Height":820},"children":[
            {"elementType":4,"frame":{"X":0,"Y":0,"Width":1180,"Height":820},"children":[
                {"elementType":9,"label":"Go","frame":{"X":100,"Y":50,"Width":80,"Height":40}}]}]}}"#;
        let tree = parse_ios_axelement(json, Some((1180, 820))).expect("parse");
        let go = sized(find(tree.root.as_ref().unwrap(), "Go"));
        assert_eq!(
            (
                go.bounds.left,
                go.bounds.top,
                go.bounds.right,
                go.bounds.bottom
            ),
            (100, 50, 180, 90)
        );
    }
}
