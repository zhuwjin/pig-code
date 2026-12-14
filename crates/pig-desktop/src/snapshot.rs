use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::platform::{A11yNode, Rect, WindowInfo};

/// Maximum number of short `@dN` refs emitted per snapshot to keep token budgets lean.
pub(crate) const MAX_SNAPSHOT_REFS: usize = 300;
/// Maximum serialized snapshot length (bytes) before truncation.
const MAX_SNAPSHOT_BYTES: usize = 24 * 1024;

/// Query criteria for `Desktop find` / `Desktop wait_for`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ElementQuery {
    pub role: Option<String>,
    pub name: Option<String>,
    pub value: Option<String>,
    pub automation_id: Option<String>,
    pub interactive_only: bool,
}

/// Public snapshot element summary returned by `find` and `get_element`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ElementInfo {
    pub ref_id: String,
    pub window_id: String,
    pub role: String,
    pub name: String,
    pub automation_id: Option<String>,
    pub value: Option<String>,
    pub toggle_state: Option<String>,
    pub expanded: Option<bool>,
    pub selected: Option<bool>,
    pub enabled: bool,
    pub bounds: Rect,
}

/// Cached target metadata for a single `@dN` element reference from the latest snapshot.
#[derive(Clone, Debug)]
pub(crate) struct RefEntry {
    pub ref_id: String,
    pub index: usize,
    pub window_id: String,
    pub runtime_id: Vec<i32>,
    pub role: String,
    pub name: String,
    pub automation_id: Option<String>,
    pub value: Option<String>,
    pub toggle_state: Option<String>,
    pub expanded: Option<bool>,
    pub selected: Option<bool>,
    pub enabled: bool,
    pub interactive: bool,
    pub bounds: Rect,
}

impl RefEntry {
    pub(crate) fn to_info(&self) -> ElementInfo {
        ElementInfo {
            ref_id: self.ref_id.clone(),
            window_id: self.window_id.clone(),
            role: self.role.clone(),
            name: self.name.clone(),
            automation_id: self.automation_id.clone(),
            value: self.value.clone(),
            toggle_state: self.toggle_state.clone(),
            expanded: self.expanded,
            selected: self.selected,
            enabled: self.enabled,
            bounds: self.bounds,
        }
    }

    pub(crate) fn matches(&self, query: &ElementQuery) -> bool {
        if query.interactive_only && !self.interactive {
            return false;
        }
        if let Some(role) = query.role.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            let q = role.to_ascii_lowercase();
            let r = self.role.to_ascii_lowercase();
            if r != q && !r.contains(&q) {
                return false;
            }
        }
        if let Some(name) = query.name.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            let q = name.to_ascii_lowercase();
            let in_name = self.name.to_ascii_lowercase().contains(&q);
            let in_val = self
                .value
                .as_deref()
                .is_some_and(|v| v.to_ascii_lowercase().contains(&q));
            if !in_name && !in_val {
                return false;
            }
        }
        if let Some(val) = query.value.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            let q = val.to_ascii_lowercase();
            if !self
                .value
                .as_deref()
                .is_some_and(|v| v.to_ascii_lowercase().contains(&q))
            {
                return false;
            }
        }
        if let Some(aid) = query
            .automation_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let q = aid.to_ascii_lowercase();
            if !self
                .automation_id
                .as_deref()
                .is_some_and(|a| a.to_ascii_lowercase().contains(&q))
            {
                return false;
            }
        }
        true
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct SnapshotCache {
    pub refs: HashMap<String, RefEntry>,
    pub ordered: Vec<RefEntry>,
}

impl SnapshotCache {
    pub(crate) fn resolve(&self, raw_ref: &str) -> Option<&RefEntry> {
        let trimmed = raw_ref.trim();
        if let Some(found) = self.refs.get(trimmed) {
            return Some(found);
        }
        if let Some(stripped) = trimmed.strip_prefix('@') {
            return self.refs.get(&format!("@{stripped}"));
        }
        self.refs.get(&format!("@{trimmed}"))
    }

    pub(crate) fn find_matching(&self, query: &ElementQuery, limit: usize) -> Vec<ElementInfo> {
        self.ordered
            .iter()
            .filter(|e| e.matches(query))
            .take(limit)
            .map(RefEntry::to_info)
            .collect()
    }
}

fn is_interactive_role(role: &str) -> bool {
    matches!(
        role,
        "button"
            | "edit"
            | "text_field"
            | "combobox"
            | "checkbox"
            | "radio_button"
            | "hyperlink"
            | "link"
            | "menu_item"
            | "tab_item"
            | "list_item"
            | "tree_item"
            | "slider"
            | "split_button"
            | "spinner"
            | "data_item"
            | "toggle_button"
    )
}

fn is_informative_role(role: &str) -> bool {
    matches!(
        role,
        "window"
            | "dialog"
            | "document"
            | "menu"
            | "menu_bar"
            | "toolbar"
            | "tab"
            | "list"
            | "tree"
            | "table"
            | "text"
            | "heading"
            | "status_bar"
    )
}

fn clean_inline(text: &str, max_chars: usize) -> String {
    let collapsed: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let chars: Vec<char> = collapsed.chars().collect();
    if chars.len() > max_chars {
        let mut out: String = chars[..max_chars.saturating_sub(1)].iter().collect();
        out.push('…');
        out
    } else {
        collapsed
    }
}

/// Prune an [`A11yNode`] tree into a compact indented text snapshot plus a [`SnapshotCache`]
/// mapping `@d1`, `@d2`, ... to element metadata and screen bounding boxes.
pub(crate) fn build_snapshot(
    window: &WindowInfo,
    root: &A11yNode,
    interactive_only: bool,
) -> (String, SnapshotCache) {
    let mut cache = SnapshotCache {
        refs: HashMap::new(),
        ordered: Vec::new(),
    };
    let mut lines = Vec::new();
    lines.push(format!(
        "Window: \"{}\" (id: {}, app: {}, pid: {}, bounds: {},{} {}x{})",
        clean_inline(&window.title, 80),
        window.id,
        window.app,
        window.pid,
        window.bounds.x,
        window.bounds.y,
        window.bounds.width,
        window.bounds.height,
    ));

    let mut total_bytes = lines[0].len();
    let mut truncated = false;

    fn visit(
        node: &A11yNode,
        depth: usize,
        window_id: &str,
        interactive_only: bool,
        cache: &mut SnapshotCache,
        lines: &mut Vec<String>,
        total_bytes: &mut usize,
        truncated: &mut bool,
    ) {
        if *truncated {
            return;
        }
        if node.offscreen && !node.interactive && node.children.is_empty() {
            return;
        }
        let interactive = node.interactive || is_interactive_role(&node.role);
        let name = clean_inline(&node.name, 72);
        let value = node
            .value
            .as_deref()
            .map(|v| clean_inline(v, 64))
            .filter(|v| !v.is_empty());
        let has_bounds = node.bounds.width > 0 && node.bounds.height > 0;

        let should_emit = if interactive_only {
            interactive && has_bounds && node.enabled
        } else {
            interactive
                || (!name.is_empty() && (is_informative_role(&node.role) || has_bounds))
                || value.is_some()
        };

        let next_depth = if should_emit {
            let assign_ref = has_bounds
                && cache.ordered.len() < MAX_SNAPSHOT_REFS
                && ((interactive && node.enabled)
                    || (!interactive_only
                        && !node.runtime_id.is_empty()
                        && matches!(
                            node.role.as_str(),
                            "dialog" | "toolbar" | "tab" | "list" | "tree" | "table" | "menu"
                        )));
            let ref_tag = if assign_ref {
                let index = cache.ordered.len() + 1;
                let ref_id = format!("@d{index}");
                let entry = RefEntry {
                    ref_id: ref_id.clone(),
                    index,
                    window_id: window_id.to_string(),
                    runtime_id: node.runtime_id.clone(),
                    role: node.role.clone(),
                    name: name.clone(),
                    automation_id: node.automation_id.clone(),
                    value: value.clone(),
                    toggle_state: node.toggle_state.clone(),
                    expanded: node.expanded,
                    selected: node.selected,
                    enabled: node.enabled,
                    interactive,
                    bounds: node.bounds,
                };
                cache.refs.insert(ref_id.clone(), entry.clone());
                cache.ordered.push(entry);
                Some(ref_id)
            } else {
                None
            };

            let indent = "  ".repeat(depth.min(8));
            let mut line = format!("{indent}- {}", node.role);
            if !name.is_empty() {
                line.push_str(&format!(" \"{name}\""));
            }
            if let Some(ref_id) = ref_tag {
                line.push_str(&format!(" {ref_id}"));
            }
            if has_bounds && (interactive || depth <= 1) {
                line.push_str(&format!(
                    " [{},{} {}x{}]",
                    node.bounds.x, node.bounds.y, node.bounds.width, node.bounds.height
                ));
            }
            if let Some(val) = value {
                line.push_str(&format!(" value=\"{val}\""));
            }
            if !node.enabled {
                line.push_str(" (disabled)");
            }
            if let Some(state) = node.toggle_state.as_deref() {
                line.push_str(&format!(" ({state})"));
            }
            if let Some(exp) = node.expanded {
                line.push_str(if exp { " (expanded)" } else { " (collapsed)" });
            }
            if node.selected == Some(true) {
                line.push_str(" (selected)");
            }
            if *total_bytes + line.len() + 1 > MAX_SNAPSHOT_BYTES {
                *truncated = true;
                return;
            }
            *total_bytes += line.len() + 1;
            lines.push(line);
            depth + 1
        } else {
            depth
        };

        for child in &node.children {
            visit(
                child,
                next_depth,
                window_id,
                interactive_only,
                cache,
                lines,
                total_bytes,
                truncated,
            );
            if *truncated {
                return;
            }
        }
    }

    visit(
        root,
        0,
        &window.id,
        interactive_only,
        &mut cache,
        &mut lines,
        &mut total_bytes,
        &mut truncated,
    );

    if truncated {
        lines.push(format!(
            "... [snapshot truncated; {} refs captured]",
            cache.ordered.len()
        ));
    } else if cache.ordered.is_empty() {
        lines.push("(no interactive accessibility elements found — use `screenshot` + coordinate `click`/`type` for custom-drawn or canvas UIs)".to_string());
    } else {
        lines.push(format!(
            "({} refs: @d1..@d{})",
            cache.ordered.len(),
            cache.ordered.len()
        ));
    }

    (lines.join("\n"), cache)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_snapshot_assigns_refs_and_finds_by_query() {
        let win = WindowInfo {
            id: "0x100".into(),
            title: "Notepad".into(),
            app: "notepad.exe".into(),
            pid: 42,
            bounds: Rect {
                x: 0,
                y: 0,
                width: 800,
                height: 600,
            },
            focused: true,
        };
        let tree = A11yNode {
            role: "window".into(),
            name: "Notepad".into(),
            bounds: win.bounds,
            enabled: true,
            runtime_id: vec![1],
            children: vec![
                A11yNode {
                    role: "button".into(),
                    name: "Save".into(),
                    automation_id: Some("btnSave".into()),
                    bounds: Rect {
                        x: 10,
                        y: 20,
                        width: 60,
                        height: 24,
                    },
                    enabled: true,
                    interactive: true,
                    runtime_id: vec![1, 2],
                    ..Default::default()
                },
                A11yNode {
                    role: "checkbox".into(),
                    name: "Word Wrap".into(),
                    toggle_state: Some("checked".into()),
                    bounds: Rect {
                        x: 10,
                        y: 50,
                        width: 100,
                        height: 20,
                    },
                    enabled: true,
                    interactive: true,
                    runtime_id: vec![1, 3],
                    ..Default::default()
                },
            ],
            ..Default::default()
        };

        let (text, cache) = build_snapshot(&win, &tree, false);
        assert!(text.contains("@d1"));
        assert!(text.contains("Save"));
        assert!(text.contains("(checked)"));
        assert_eq!(cache.ordered.len(), 2);
        assert_eq!(cache.resolve("@d1").unwrap().name, "Save");
        assert_eq!(cache.resolve("d2").unwrap().toggle_state.as_deref(), Some("checked"));

        let matches = cache.find_matching(
            &ElementQuery {
                role: Some("checkbox".into()),
                name: Some("wrap".into()),
                ..Default::default()
            },
            10,
        );
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].ref_id, "@d2");
    }
}
