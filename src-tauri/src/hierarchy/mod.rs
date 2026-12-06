// Copyright (c) 2026 Ethan Morisset
// SPDX-License-Identifier: BUSL-1.1

//! UI hierarchy dump + parse.
//!
//! Primary path: shell out to `maestro --device <serial> hierarchy` which uses
//! Maestro's on-device driver. This driver exposes Compose semantics nodes,
//! React Native widgets, and accessibility metadata that raw `uiautomator dump`
//! does not surface, and stays in sync with whatever Maestro CLI is installed.
//!
//! Fast path (opt-in): spawn a `maestro mcp` keeper once to install+start the
//! on-device driver, then talk gRPC directly to it (port 7001 via adb
//! forward). Bindings for that gRPC service are generated from
//! `proto/maestro_android.proto` and re-exported via the `proto` submodule.
//!
//! `parse_xml` is kept for the unit-test fixture (UIAutomator XML format)
//! and is also what consumes the driver's direct `ViewHierarchyResponse`.

pub mod driver_keeper;
pub mod grpc_client;
pub mod ios;
pub mod proto;
pub mod web;

use std::collections::HashMap;
use std::process::Command;

use quick_xml::events::Event;
use quick_xml::reader::Reader;
use quick_xml::XmlVersion;
use serde::{Deserialize, Serialize};
use tracing::{debug, info};

use crate::error::{AppError, AppResult};
use crate::process_ext::CommandExtNoWindow;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bounds {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Bounds {
    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.left && x < self.right && y >= self.top && y < self.bottom
    }

    pub fn area(&self) -> i64 {
        let w = (self.right - self.left).max(0) as i64;
        let h = (self.bottom - self.top).max(0) as i64;
        w * h
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UINode {
    pub id: String,
    pub resource_id: Option<String>,
    pub text: Option<String>,
    pub content_desc: Option<String>,
    pub class_name: String,
    pub package: String,
    pub bounds: Bounds,
    pub clickable: bool,
    pub enabled: bool,
    pub focused: bool,
    /// Accessibility attributes Maestro exposes but the inspector doesn't
    /// need. Read by the `a11y` audit; defaults to "unknown" everywhere a
    /// source doesn't provide them (iOS, web, older fixtures).
    #[serde(default)]
    pub a11y: A11yAttrs,
    pub children: Vec<UINode>,
}

/// Optional accessibility metadata. Every field is `None` when the source
/// didn't report it, so rules can tell "false" apart from "not exposed".
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct A11yAttrs {
    pub checkable: Option<bool>,
    pub checked: Option<bool>,
    pub selected: Option<bool>,
    pub focusable: Option<bool>,
    pub scrollable: Option<bool>,
    pub hint_text: Option<String>,
    pub important_for_accessibility: Option<bool>,
    pub error: Option<String>,
}

impl A11yAttrs {
    /// Builds the attributes from a key/value attribute map, accepting both
    /// the UiAutomator XML names and the Maestro JSON names.
    pub fn from_attr_map<'a, F>(get: F) -> Self
    where
        F: Fn(&str) -> Option<&'a str>,
    {
        let flag = |keys: &[&str]| keys.iter().find_map(|k| get(k)).map(|v| v == "true");
        let text = |keys: &[&str]| {
            keys.iter()
                .find_map(|k| get(k))
                .filter(|v| !v.is_empty())
                .map(str::to_string)
        };
        A11yAttrs {
            checkable: flag(&["checkable"]),
            checked: flag(&["checked"]),
            selected: flag(&["selected"]),
            focusable: flag(&["focusable"]),
            scrollable: flag(&["scrollable"]),
            hint_text: text(&["hintText", "hint"]),
            important_for_accessibility: flag(&[
                "important-for-accessibility",
                "importantForAccessibility",
            ]),
            error: text(&["error"]),
        }
    }
}

#[derive(Debug, Default, Clone)]
pub struct HierarchyTree {
    pub root: Option<UINode>,
    pub xml_raw: String,
}

/// Number of attempts when the on-device driver isn't ready yet (e.g. after a
/// `maestro test` was killed and the driver process is restarting).
const HIERARCHY_RETRIES: usize = 3;
/// Shorter than it was historically (800 ms): in practice the on-device
/// driver recovers in ~100–200 ms, and a long sleep here compounds with the
/// subprocess spawn cost to push total hierarchy time into multi-second
/// territory on flaky/warmup paths.
const RETRY_DELAY: std::time::Duration = std::time::Duration::from_millis(250);

/// Resolves to the user's `maestro` install — see `crate::tool_paths` for
/// the full priority chain (user override → env → common paths → shell).
fn maestro_bin() -> String {
    crate::tool_paths::maestro_bin()
}

/// True for errors that indicate the on-device gRPC driver isn't yet up. These
/// typically resolve in a few hundred ms, so we just wait and retry.
fn is_driver_warmup_error(stderr: &str) -> bool {
    stderr.contains("UNAVAILABLE")
        || stderr.contains("Connection refused")
        || stderr.contains("io exception")
}

pub fn dump_hierarchy(serial: &str) -> AppResult<HierarchyTree> {
    let bin = maestro_bin();
    let overall_start = std::time::Instant::now();
    let mut last_err: Option<String> = None;
    for attempt in 0..HIERARCHY_RETRIES {
        let attempt_start = std::time::Instant::now();
        let output = Command::new(&bin)
            .no_window()
            // `--no-reinstall-driver`: by default maestro uninstalls +
            // reinstalls the two driver APKs on every session open and
            // uninstalls them on close (AndroidDriver.reinstallDriver=true).
            // Each ADB install triggers MIUI/HyperOS's "Install via USB"
            // Accept/Refuse popup on Xiaomi devices, so per-dump sessions
            // turn inspect mode into a popup storm. With the flag, the
            // driver installs once if missing and then persists; the
            // `maestro mcp` keeper (which has no such flag) still reinstalls
            // on its own start, keeping the driver fresh after maestro
            // upgrades.
            .args(["--udid", serial, "hierarchy", "--no-reinstall-driver"])
            .output()
            .map_err(|e| {
                if e.kind() == std::io::ErrorKind::NotFound {
                    AppError::RunnerNotFound
                } else {
                    AppError::Io(e)
                }
            })?;
        let subprocess_ms = attempt_start.elapsed().as_millis();

        if output.status.success() {
            let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
            let parse_start = std::time::Instant::now();
            let result = parse_maestro_json(&stdout);
            let parse_ms = parse_start.elapsed().as_millis();
            info!(
                attempt,
                subprocess_ms,
                parse_ms,
                total_ms = overall_start.elapsed().as_millis(),
                bytes = stdout.len(),
                "hierarchy dump complete"
            );
            return result;
        }

        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        info!(
            attempt,
            subprocess_ms,
            warmup = is_driver_warmup_error(&stderr),
            "hierarchy dump attempt failed"
        );
        last_err = Some(stderr.clone());
        if attempt + 1 < HIERARCHY_RETRIES && is_driver_warmup_error(&stderr) {
            debug!(attempt, "driver not ready, retrying in {:?}", RETRY_DELAY);
            std::thread::sleep(RETRY_DELAY);
            continue;
        }
        break;
    }

    let raw = last_err.unwrap_or_default();
    // Surface a short, actionable message; the full stack trace lives in the
    // logs for debugging.
    let summary = raw
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("unknown error")
        .trim()
        .to_string();
    debug!(stderr = %raw, "maestro hierarchy failed");
    Err(AppError::HierarchyParse(format!(
        "maestro hierarchy failed: {summary}. The on-device driver may not be up — try again in a moment, or run `maestro test` once to (re)install the driver."
    )))
}

/// Parse the JSON output of `maestro hierarchy`. The CLI may print log lines
/// before the JSON payload, so we locate the first `{` and parse from there.
pub fn parse_maestro_json(raw: &str) -> AppResult<HierarchyTree> {
    let start = raw.find('{').ok_or_else(|| {
        AppError::HierarchyParse("no JSON object found in maestro hierarchy output".into())
    })?;
    let json = &raw[start..];
    let root: MaestroNode = serde_json::from_str(json)
        .map_err(|e| AppError::HierarchyParse(format!("JSON parse error: {e}")))?;
    let mut next_index = 0usize;
    let ui_root = convert_maestro_node(root, &mut next_index);
    Ok(HierarchyTree {
        root: Some(ui_root),
        xml_raw: raw.to_string(),
    })
}

#[derive(Debug, Deserialize)]
struct MaestroNode {
    #[serde(default)]
    attributes: HashMap<String, String>,
    #[serde(default)]
    children: Vec<MaestroNode>,
}

fn convert_maestro_node(node: MaestroNode, next_index: &mut usize) -> UINode {
    let attrs = &node.attributes;
    let bounds = attrs
        .get("bounds")
        .and_then(|s| parse_bounds(s))
        .unwrap_or(Bounds {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        });
    let id = next_index.to_string();
    *next_index += 1;
    let children = node
        .children
        .into_iter()
        .map(|c| convert_maestro_node(c, next_index))
        .collect();

    UINode {
        id,
        resource_id: attrs.get("resource-id").cloned().filter(|s| !s.is_empty()),
        text: attrs.get("text").cloned().filter(|s| !s.is_empty()),
        // Maestro/Compose may surface accessibility under `accessibilityText`
        // (Compose's contentDescription) or the legacy `content-desc`.
        content_desc: attrs
            .get("content-desc")
            .or_else(|| attrs.get("accessibilityText"))
            .cloned()
            .filter(|s| !s.is_empty()),
        class_name: attrs.get("class").cloned().unwrap_or_default(),
        package: attrs.get("package").cloned().unwrap_or_default(),
        bounds,
        clickable: attrs.get("clickable").map(|s| s == "true").unwrap_or(false),
        enabled: attrs.get("enabled").map(|s| s == "true").unwrap_or(true),
        focused: attrs.get("focused").map(|s| s == "true").unwrap_or(false),
        a11y: A11yAttrs::from_attr_map(|k| attrs.get(k).map(String::as_str)),
        children,
    }
}

/// Parse a UIAutomator XML dump into a tree.
///
/// Real-world Maestro / UiAutomator dumps commonly emit *several*
/// top-level `<node>` children directly under `<hierarchy>` — one per
/// visible window (system UI status bar + navigation bar + the app
/// itself + any overlay like Samsung's edge panel trigger). We collect
/// all of them into `top_level` and wrap them in a synthetic root
/// when there's more than one so the inspector sees the full screen
/// instead of only the last window dumped.
pub fn parse_xml(xml: &str) -> AppResult<HierarchyTree> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);

    let mut stack: Vec<UINode> = Vec::new();
    let mut top_level: Vec<UINode> = Vec::new();
    let mut next_index: usize = 0;

    loop {
        match reader
            .read_event()
            .map_err(|e| AppError::HierarchyParse(e.to_string()))?
        {
            Event::Eof => break,
            Event::Start(e) if e.name().as_ref() == "node" => {
                let node = build_node(&e, &mut next_index)?;
                stack.push(node);
            }
            Event::Empty(e) if e.name().as_ref() == "node" => {
                let node = build_node(&e, &mut next_index)?;
                push_complete(node, &mut stack, &mut top_level);
            }
            Event::End(e) if e.name().as_ref() == "node" => {
                if let Some(node) = stack.pop() {
                    push_complete(node, &mut stack, &mut top_level);
                }
            }
            _ => {}
        }
    }

    Ok(HierarchyTree {
        root: build_root(top_level, &mut next_index),
        xml_raw: xml.to_string(),
    })
}

fn push_complete(node: UINode, stack: &mut [UINode], top_level: &mut Vec<UINode>) {
    match stack.last_mut() {
        Some(parent) => parent.children.push(node),
        None => top_level.push(node),
    }
}

/// Collapse top-level siblings into a single root. If the dump only
/// had one top-level `<node>` (the classic UiAutomator fixture case),
/// return it as-is to preserve existing semantics and tests. Otherwise
/// synthesize a parent whose bounds span the union of the children,
/// so hit-testing and overlay scaling on the frontend still work.
fn build_root(children: Vec<UINode>, next_index: &mut usize) -> Option<UINode> {
    match children.len() {
        0 => None,
        1 => children.into_iter().next(),
        _ => {
            let bounds = children.iter().fold(
                Bounds {
                    left: 0,
                    top: 0,
                    right: 0,
                    bottom: 0,
                },
                |mut acc, c| {
                    if c.bounds.right > acc.right {
                        acc.right = c.bounds.right;
                    }
                    if c.bounds.bottom > acc.bottom {
                        acc.bottom = c.bounds.bottom;
                    }
                    acc
                },
            );
            let id = next_index.to_string();
            *next_index += 1;
            Some(UINode {
                id,
                resource_id: None,
                text: None,
                content_desc: None,
                class_name: "hierarchy".to_string(),
                package: String::new(),
                bounds,
                clickable: false,
                enabled: true,
                focused: false,
                a11y: Default::default(),
                children,
            })
        }
    }
}

fn build_node(e: &quick_xml::events::BytesStart<'_>, next_index: &mut usize) -> AppResult<UINode> {
    let mut resource_id: Option<String> = None;
    let mut text: Option<String> = None;
    let mut content_desc: Option<String> = None;
    let mut class_name = String::new();
    let mut package = String::new();
    let mut bounds = Bounds {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    let mut clickable = false;
    let mut enabled = false;
    let mut focused = false;
    let mut extra: HashMap<String, String> = HashMap::new();

    for attr in e.attributes().flatten() {
        let key = attr.key.as_ref();
        // Spec-compliant attribute normalization turns literal tab/CR/LF
        // into spaces, but UiAutomator escapes newlines as `&#10;`, and
        // character references are preserved, so multi-line text survives.
        let value = attr
            .normalized_value(XmlVersion::Implicit1_0)
            .map_err(|err| AppError::HierarchyParse(err.to_string()))?;
        match key {
            // Note: we deliberately ignore the XML `index` attribute
            // here. UiAutomator dumps give every first-child node
            // `index="0"`, so it's *not* unique across the tree — using
            // it as the UINode id would collide between siblings at
            // different levels and break hover/selection hit-tests in
            // the inspector. The pre-order `next_index` counter below
            // matches what parse_maestro_json does and guarantees
            // uniqueness.
            "resource-id" => resource_id = non_empty(&value),
            "text" => text = non_empty(&value),
            "content-desc" => content_desc = non_empty(&value),
            "class" => class_name = value.to_string(),
            "package" => package = value.to_string(),
            "bounds" => {
                bounds = parse_bounds(&value)
                    .ok_or_else(|| AppError::HierarchyParse(format!("invalid bounds: {value}")))?
            }
            "clickable" => clickable = value == "true",
            "enabled" => enabled = value == "true",
            "focused" => focused = value == "true",
            "checkable"
            | "checked"
            | "selected"
            | "focusable"
            | "scrollable"
            | "hint"
            | "hintText"
            | "error"
            | "important-for-accessibility" => {
                extra.insert(key.to_owned(), value.to_string());
            }
            _ => {}
        }
    }

    let id = next_index.to_string();
    *next_index += 1;

    Ok(UINode {
        id,
        resource_id,
        text,
        content_desc,
        class_name,
        package,
        bounds,
        clickable,
        enabled,
        focused,
        a11y: A11yAttrs::from_attr_map(|k| extra.get(k).map(String::as_str)),
        children: Vec::new(),
    })
}

fn non_empty(s: &str) -> Option<String> {
    if s.is_empty() {
        None
    } else {
        Some(s.to_string())
    }
}

/// Parse a UIAutomator bounds string of the form "[l,t][r,b]".
pub fn parse_bounds(s: &str) -> Option<Bounds> {
    let bytes = s.as_bytes();
    if bytes.first() != Some(&b'[') {
        return None;
    }
    let mut nums: Vec<i32> = Vec::with_capacity(4);
    let mut current = String::new();
    for &b in bytes {
        match b {
            b'-' | b'0'..=b'9' => current.push(b as char),
            b',' | b']' if !current.is_empty() => {
                nums.push(current.parse().ok()?);
                current.clear();
            }
            _ => {}
        }
    }
    if nums.len() != 4 {
        return None;
    }
    Some(Bounds {
        left: nums[0],
        top: nums[1],
        right: nums[2],
        bottom: nums[3],
    })
}

/// Walk the tree and call `f` on every node (depth-first preorder).
pub fn walk<'a, F: FnMut(&'a UINode)>(node: &'a UINode, f: &mut F) {
    f(node);
    for child in &node.children {
        walk(child, f);
    }
}

/// Number of nodes in the tree (for tests / metrics).
pub fn count(tree: &HierarchyTree) -> usize {
    fn rec(n: &UINode) -> usize {
        1 + n.children.iter().map(rec).sum::<usize>()
    }
    tree.root.as_ref().map(rec).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SETTINGS_DUMP: &str = include_str!("../../tests/fixtures/settings_dump.xml");

    #[test]
    fn parses_bounds_simple() {
        let b = parse_bounds("[0,0][1080,2400]").unwrap();
        assert_eq!(b.left, 0);
        assert_eq!(b.top, 0);
        assert_eq!(b.right, 1080);
        assert_eq!(b.bottom, 2400);
    }

    #[test]
    fn parses_bounds_negative() {
        let b = parse_bounds("[-10,-20][100,200]").unwrap();
        assert_eq!(b.left, -10);
        assert_eq!(b.top, -20);
    }

    #[test]
    fn rejects_invalid_bounds() {
        assert!(parse_bounds("garbage").is_none());
        assert!(parse_bounds("[1,2]").is_none());
    }

    #[test]
    fn bounds_contains_point() {
        let b = Bounds {
            left: 10,
            top: 20,
            right: 100,
            bottom: 200,
        };
        assert!(b.contains(10, 20));
        assert!(b.contains(50, 50));
        assert!(!b.contains(100, 50));
        assert!(!b.contains(9, 50));
    }

    #[test]
    fn parses_settings_fixture() {
        let tree = parse_xml(SETTINGS_DUMP).expect("parse");
        let root = tree.root.as_ref().expect("root");
        assert_eq!(root.class_name, "android.widget.FrameLayout");
        assert_eq!(root.package, "com.android.settings");
        assert_eq!(root.bounds.right, 1080);
        assert!(count(&tree) >= 5);
    }

    #[test]
    fn extracts_text_and_resource_id() {
        let tree = parse_xml(SETTINGS_DUMP).expect("parse");
        let mut found_search = false;
        let mut found_wifi_text = false;
        walk(tree.root.as_ref().unwrap(), &mut |n| {
            if n.resource_id.as_deref() == Some("com.android.settings:id/search_action_bar") {
                found_search = true;
            }
            if n.text.as_deref() == Some("Wi-Fi") {
                found_wifi_text = true;
            }
        });
        assert!(found_search, "search bar resource-id missing");
        assert!(found_wifi_text, "Wi-Fi text missing");
    }

    #[test]
    fn parses_clickable_flag() {
        let tree = parse_xml(SETTINGS_DUMP).expect("parse");
        let mut clickable_count = 0;
        walk(tree.root.as_ref().unwrap(), &mut |n| {
            if n.clickable {
                clickable_count += 1;
            }
        });
        assert!(clickable_count >= 2);
    }

    #[test]
    fn empty_xml_returns_no_root() {
        let tree =
            parse_xml("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<hierarchy/>").expect("parse");
        assert!(tree.root.is_none());
    }

    #[test]
    fn keeps_escaped_newlines_in_text() {
        let tree = parse_xml(
            "<hierarchy><node text=\"Line 1&#10;Line 2\" bounds=\"[0,0][1,1]\" class=\"X\" package=\"p\"/></hierarchy>",
        )
        .expect("parse");
        assert_eq!(tree.root.unwrap().text.as_deref(), Some("Line 1\nLine 2"));
    }

    #[test]
    fn truncated_xml_errors() {
        // Unclosed tag — quick-xml flags this on read.
        let res = parse_xml("<hierarchy><node bounds=\"[0,0][1,1]\" class=\"X\" package=\"p\"");
        assert!(res.is_err());
    }

    #[test]
    fn parses_maestro_json_output() {
        let json = r#"{
            "attributes": {
                "bounds": "[0,0][1080,2400]",
                "class": "android.widget.FrameLayout",
                "package": "com.x",
                "resource-id": "",
                "text": "",
                "clickable": "false",
                "enabled": "true"
            },
            "children": [
                {
                    "attributes": {
                        "bounds": "[100,200][500,300]",
                        "class": "androidx.compose.ui.platform.ComposeView",
                        "package": "com.x",
                        "resource-id": "com.x:id/btn",
                        "text": "Sign in",
                        "clickable": "true",
                        "enabled": "true"
                    },
                    "children": []
                }
            ]
        }"#;
        let tree = parse_maestro_json(json).expect("parse");
        let root = tree.root.as_ref().expect("root");
        assert_eq!(root.class_name, "android.widget.FrameLayout");
        assert_eq!(root.bounds.right, 1080);
        assert_eq!(root.children.len(), 1);
        let btn = &root.children[0];
        assert_eq!(btn.text.as_deref(), Some("Sign in"));
        assert_eq!(btn.resource_id.as_deref(), Some("com.x:id/btn"));
        assert!(btn.clickable);
    }

    #[test]
    fn keeps_accessibility_attributes_from_maestro_json() {
        let json = r#"{"attributes": {
            "bounds": "[0,0][200,100]", "class": "android.widget.Switch",
            "checkable": "true", "checked": "false", "selected": "true",
            "hintText": "Adresse e-mail", "error": "", "scrollable": "false"
        }, "children": []}"#;
        let root = parse_maestro_json(json).unwrap().root.unwrap();
        assert_eq!(root.a11y.checkable, Some(true));
        assert_eq!(root.a11y.checked, Some(false));
        assert_eq!(root.a11y.selected, Some(true));
        assert_eq!(root.a11y.hint_text.as_deref(), Some("Adresse e-mail"));
        assert_eq!(root.a11y.error, None);
        assert_eq!(root.a11y.important_for_accessibility, None);
    }

    #[test]
    fn keeps_accessibility_attributes_from_xml() {
        let xml = r#"<hierarchy><node class="android.widget.CheckBox" bounds="[0,0][100,100]" checkable="true" checked="true" focusable="true" clickable="true" enabled="true"/></hierarchy>"#;
        let root = parse_xml(xml).unwrap().root.unwrap();
        assert_eq!(root.a11y.checkable, Some(true));
        assert_eq!(root.a11y.checked, Some(true));
        assert_eq!(root.a11y.focusable, Some(true));
        assert_eq!(root.a11y.selected, None);
    }

    #[test]
    fn deserializes_node_without_a11y_field() {
        // The front sends nodes back (suggest_selectors); older payloads
        // have no `a11y` key.
        let n: UINode = serde_json::from_str(
            r#"{"id":"0","resource_id":null,"text":null,"content_desc":null,"class_name":"x","package":"p",
                "bounds":{"left":0,"top":0,"right":1,"bottom":1},"clickable":false,"enabled":true,"focused":false,"children":[]}"#,
        )
        .unwrap();
        assert_eq!(n.a11y, A11yAttrs::default());
    }

    #[test]
    fn parses_maestro_json_with_log_prefix() {
        // Maestro CLI sometimes prints status lines before the JSON payload.
        let raw = "Setting up Maestro on device...\nDone\n{\
            \"attributes\":{\"bounds\":\"[0,0][10,10]\",\"class\":\"View\",\"package\":\"p\"},\
            \"children\":[]}";
        let tree = parse_maestro_json(raw).expect("parse");
        assert!(tree.root.is_some());
    }

    fn node_xml(attrs: &str) -> String {
        format!("<hierarchy><node {attrs} bounds=\"[0,0][10,10]\" class=\"X\" package=\"p\"/></hierarchy>")
    }

    fn parse_one(attrs: &str) -> AppResult<UINode> {
        parse_xml(&node_xml(attrs)).map(|t| t.root.expect("root"))
    }

    fn count_nodes(n: &UINode) -> usize {
        1 + n.children.iter().map(count_nodes).sum::<usize>()
    }

    fn ids(n: &UINode, out: &mut Vec<String>) {
        out.push(n.id.clone());
        n.children.iter().for_each(|c| ids(c, out));
    }

    #[test]
    fn decodes_predefined_and_numeric_entities() {
        let n = parse_one(
            r#"text="Tom &amp; Jerry &lt;3 &quot;hi&quot; &apos;yo&apos;" content-desc="Caf&#233; &#x1F680;""#,
        )
        .unwrap();
        assert_eq!(n.text.as_deref(), Some(r#"Tom & Jerry <3 "hi" 'yo'"#));
        assert_eq!(n.content_desc.as_deref(), Some("Café 🚀"));
    }

    #[test]
    fn keeps_raw_non_ascii_text() {
        let n = parse_one(r#"text="日本語 · Ελληνικά · emoji 🚀👍🏽" resource-id="com.x:id/çà""#)
            .unwrap();
        assert_eq!(n.text.as_deref(), Some("日本語 · Ελληνικά · emoji 🚀👍🏽"));
        assert_eq!(n.resource_id.as_deref(), Some("com.x:id/çà"));
    }

    #[test]
    fn literal_whitespace_in_attributes_is_normalized() {
        // XML 1.0 attribute normalization: raw tab/CR/LF become spaces,
        // CRLF collapses to one newline first, and only character references
        // survive (see keeps_escaped_newlines_in_text).
        let n = parse_one("text=\"a\tb\nc\r\nd\"").unwrap();
        assert_eq!(n.text.as_deref(), Some("a b c d"));
    }

    #[test]
    fn unknown_entity_is_a_parse_error() {
        let err = parse_one(r#"text="&nbsp;""#).unwrap_err();
        assert!(matches!(err, AppError::HierarchyParse(_)), "{err:?}");
    }

    #[test]
    fn empty_attributes_become_none() {
        let n = parse_one(r#"text="" resource-id="" content-desc="""#).unwrap();
        assert_eq!((n.text, n.resource_id, n.content_desc), (None, None, None));
    }

    #[test]
    fn mismatched_end_tag_errors() {
        let res = parse_xml(
            "<hierarchy><node bounds=\"[0,0][1,1]\" class=\"X\" package=\"p\"></nod></hierarchy>",
        );
        assert!(matches!(res, Err(AppError::HierarchyParse(_))));
    }

    #[test]
    fn invalid_bounds_attribute_errors() {
        let err = parse_one_with_bounds("[0,0][abc]").unwrap_err();
        assert!(err.to_string().contains("invalid bounds"), "{err}");
    }

    fn parse_one_with_bounds(b: &str) -> AppResult<HierarchyTree> {
        parse_xml(&format!(
            "<hierarchy><node bounds=\"{b}\" class=\"X\" package=\"p\"/></hierarchy>"
        ))
    }

    #[test]
    fn ignores_declaration_comments_and_foreign_elements() {
        let xml = r#"<?xml version='1.0' encoding='UTF-8' standalone='yes' ?>
<!-- dumped by uiautomator -->
<hierarchy rotation="0">
  <meta foo="bar"/>
  <node class="Root" package="p" bounds="[0,0][100,100]" unknown-attr="x">
    <extra><node class="Inner" package="p" bounds="[0,0][50,50]" text="in"/></extra>
  </node>
</hierarchy>"#;
        let root = parse_xml(xml).unwrap().root.unwrap();
        assert_eq!(root.class_name, "Root");
        assert_eq!(root.children.len(), 1);
        assert_eq!(root.children[0].text.as_deref(), Some("in"));
    }

    #[test]
    fn nested_nodes_keep_structure_and_unique_preorder_ids() {
        let xml = r#"<hierarchy>
<node class="A" package="p" bounds="[0,0][100,100]">
  <node class="B" package="p" bounds="[0,0][50,50]">
    <node class="C" package="p" bounds="[0,0][10,10]"/>
    <node class="D" package="p" bounds="[10,0][20,10]"></node>
  </node>
  <node class="E" package="p" bounds="[50,50][100,100]"/>
</node>
</hierarchy>"#;
        let root = parse_xml(xml).unwrap().root.unwrap();
        let classes: Vec<&str> = root.children[0]
            .children
            .iter()
            .map(|n| n.class_name.as_str())
            .collect();
        assert_eq!(root.class_name, "A");
        assert_eq!(root.children[0].class_name, "B");
        assert_eq!(classes, ["C", "D"]);
        assert_eq!(root.children[1].class_name, "E");
        let mut all = Vec::new();
        ids(&root, &mut all);
        assert_eq!(all, ["0", "1", "2", "3", "4"]);
    }

    #[test]
    fn several_windows_are_wrapped_in_a_synthetic_root() {
        let xml = r#"<hierarchy>
<node class="StatusBar" package="sys" bounds="[0,0][1080,80]"/>
<node class="App" package="app" bounds="[0,80][1080,2200]"><node class="Btn" package="app" bounds="[0,80][10,90]"/></node>
<node class="NavBar" package="sys" bounds="[0,2200][1080,2400]"/>
</hierarchy>"#;
        let root = parse_xml(xml).unwrap().root.unwrap();
        assert_eq!(root.class_name, "hierarchy");
        assert_eq!(root.children.len(), 3);
        assert_eq!(
            (root.bounds.right, root.bounds.bottom),
            (1080, 2400),
            "synthetic root spans every window"
        );
        assert_eq!(count_nodes(&root), 5);
        let mut all = Vec::new();
        ids(&root, &mut all);
        all.sort();
        all.dedup();
        assert_eq!(all.len(), 5, "ids stay unique with the synthetic root");
    }

    #[test]
    fn settings_fixture_full_shape_is_stable() {
        let root = parse_xml(SETTINGS_DUMP).unwrap().root.unwrap();
        let mut all = Vec::new();
        ids(&root, &mut all);
        let n = all.len();
        all.sort();
        all.dedup();
        assert_eq!(all.len(), n, "ids are unique");
        fn walk(n: &UINode, texts: &mut Vec<String>) {
            if let Some(t) = &n.text {
                texts.push(t.clone());
            }
            n.children.iter().for_each(|c| walk(c, texts));
        }
        let mut texts = Vec::new();
        walk(&root, &mut texts);
        assert_eq!(n, 13);
        assert_eq!(
            texts,
            [
                "Search settings",
                "Wi-Fi",
                "Connected to NeufBox-1234",
                "Bluetooth",
                "Battery",
                "87%"
            ]
        );
    }
}
