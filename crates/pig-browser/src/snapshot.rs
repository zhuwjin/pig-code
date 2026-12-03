use serde::Deserialize;

#[derive(Clone, Debug, Deserialize)]
pub struct SnapshotElement {
    #[serde(rename = "ref")]
    pub ref_id: String,
    pub role: String,
    pub label: String,
    #[serde(default)]
    pub value: Option<String>,
    #[serde(default)]
    pub href: Option<String>,
    #[serde(default)]
    pub disabled: bool,
    #[serde(default)]
    pub checked: Option<bool>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct PageSnapshot {
    pub url: String,
    pub title: String,
    pub scroll_y: i64,
    pub scroll_height: i64,
    pub viewport_height: i64,
    pub elements: Vec<SnapshotElement>,
    pub total_elements: usize,
    pub text: String,
    pub text_truncated: bool,
}

impl PageSnapshot {
    pub fn render_for_model(&self, dialog_note: Option<&str>) -> String {
        let mut out = String::new();
        out.push_str(&format!("URL: {}\n", self.url));
        if !self.title.is_empty() {
            out.push_str(&format!("Title: {}\n", self.title));
        }
        out.push_str(&format!(
            "Scroll: y={} / {} (viewport {}px)\n",
            self.scroll_y, self.scroll_height, self.viewport_height
        ));
        if let Some(dialog) = dialog_note {
            out.push_str(&format!("Auto-dismissed JS dialog: {dialog}\n"));
        }

        if !self.elements.is_empty() {
            out.push_str(&format!(
                "\nInteractive elements ({} shown of {}):\n",
                self.elements.len(),
                self.total_elements
            ));
            for el in &self.elements {
                out.push_str(&format!("  {} [{}]", el.ref_id, el.role));
                if !el.label.is_empty() {
                    out.push_str(&format!(" {:?}", el.label));
                }
                if let Some(val) = &el.value
                    && !val.is_empty()
                {
                    out.push_str(&format!(" value={:?}", val));
                }
                if let Some(checked) = el.checked {
                    out.push_str(if checked { " [checked]" } else { " [unchecked]" });
                }
                if el.disabled {
                    out.push_str(" [disabled]");
                }
                if let Some(href) = &el.href
                    && !href.is_empty()
                {
                    out.push_str(&format!(" -> {}", href));
                }
                out.push('\n');
            }
        } else {
            out.push_str("\nInteractive elements: (none)\n");
        }

        if !self.text.is_empty() {
            out.push_str("\nVisible text:\n");
            out.push_str(&self.text);
            if self.text_truncated {
                out.push_str("\n[...page text truncated; scroll or use evaluate/selector for more]");
            }
            out.push('\n');
        }
        out
    }
}

/// Side-effect-free page collector that assigns short `@e1..@eN` refs to
/// visible interactive elements (including open Shadow DOM trees) and extracts
/// compact visible page text.
pub const SNAPSHOT_SCRIPT: &str = r#"(() => {
  const MAX_ELEMENTS = 150;
  const MAX_TEXT_CHARS = 12000;
  const INTERACTIVE_TAGS = new Set(["A", "BUTTON", "INPUT", "TEXTAREA", "SELECT", "SUMMARY", "OPTION"]);
  const INTERACTIVE_ROLES = new Set([
    "button", "link", "textbox", "searchbox", "checkbox", "radio",
    "combobox", "listbox", "menuitem", "tab", "switch", "slider", "spinbutton"
  ]);
  const SKIP_TEXT_TAGS = new Set(["SCRIPT", "STYLE", "NOSCRIPT", "SVG", "TEMPLATE"]);

  const refMap = new Map();
  const elements = [];
  let totalElements = 0;

  const compact = (str, maxLen) => {
    const clean = String(str || "").replace(/\s+/g, " ").trim();
    if (!clean) return "";
    return clean.length > maxLen ? clean.slice(0, maxLen - 1) + "…" : clean;
  };

  const isVisible = (el) => {
    if (!el || el.nodeType !== 1) return false;
    const style = window.getComputedStyle(el);
    if (!style || style.display === "none" || style.visibility === "hidden" || parseFloat(style.opacity) === 0) {
      return false;
    }
    const rect = el.getBoundingClientRect();
    return rect.width > 0 && rect.height > 0;
  };

  const isInteractive = (el) => {
    const tag = el.tagName;
    if (INTERACTIVE_TAGS.has(tag)) {
      if (tag === "INPUT" && (el.type || "").toLowerCase() === "hidden") return false;
      return true;
    }
    const role = (el.getAttribute("role") || "").toLowerCase();
    if (INTERACTIVE_ROLES.has(role)) return true;
    if (el.isContentEditable) return true;
    const tabIndex = el.getAttribute("tabindex");
    if (tabIndex !== null && tabIndex !== "" && Number(tabIndex) >= 0) return true;
    return false;
  };

  const describeRole = (el) => {
    const role = (el.getAttribute("role") || "").toLowerCase();
    if (role) return role;
    const tag = el.tagName.toLowerCase();
    if (tag === "input") return `input:${(el.type || "text").toLowerCase()}`;
    if (tag === "a") return "link";
    return tag;
  };

  const describeLabel = (el) => {
    const aria = el.getAttribute("aria-label");
    if (aria && aria.trim()) return compact(aria, 100);
    const labelledBy = el.getAttribute("aria-labelledby");
    if (labelledBy) {
      const parts = labelledBy.split(/\s+/).map((id) => document.getElementById(id)?.innerText || "").join(" ");
      if (parts.trim()) return compact(parts, 100);
    }
    if (el.labels && el.labels.length > 0) {
      const txt = Array.from(el.labels).map((l) => l.innerText || "").join(" ");
      if (txt.trim()) return compact(txt, 100);
    }
    if (el.placeholder) return compact(el.placeholder, 100);
    if (el.title) return compact(el.title, 100);
    if (el.alt) return compact(el.alt, 100);
    const text = el.innerText || el.textContent || "";
    return compact(text, 100);
  };

  const walk = (root) => {
    const walker = document.createTreeWalker(root, NodeFilter.SHOW_ELEMENT);
    let node = walker.nextNode();
    while (node) {
      if (isInteractive(node) && isVisible(node)) {
        totalElements += 1;
        if (elements.length < MAX_ELEMENTS) {
          const ref = `@e${elements.length + 1}`;
          refMap.set(ref, node);
          const tag = node.tagName;
          const type = tag === "INPUT" ? (node.type || "text").toLowerCase() : "";
          let value = null;
          if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT") {
            value = type === "password"
              ? (node.value ? "••••••" : "")
              : compact(node.value, 80);
          }
          let checked = null;
          if ((tag === "INPUT" && (type === "checkbox" || type === "radio")) || node.getAttribute("aria-checked") !== null) {
            checked = tag === "INPUT" ? Boolean(node.checked) : node.getAttribute("aria-checked") === "true";
          }
          const href = tag === "A" ? compact(node.getAttribute("href") || "", 120) : null;
          elements.push({
            ref,
            role: describeRole(node),
            label: describeLabel(node),
            value,
            href: href || null,
            disabled: Boolean(node.disabled || node.getAttribute("aria-disabled") === "true"),
            checked,
          });
        }
      }
      if (node.shadowRoot) {
        walk(node.shadowRoot);
      }
      node = walker.nextNode();
    }
  };

  if (document.body) {
    walk(document.body);
  }
  window.__pigBrowserRefs = refMap;

  const root = document.querySelector("main, article") || document.body || document.documentElement;
  let rawText = "";
  if (root) {
    const clone = root.cloneNode(true);
    if (clone.querySelectorAll) {
      for (const el of clone.querySelectorAll("script,style,noscript,svg,template")) {
        el.remove();
      }
    }
    rawText = (clone.innerText || clone.textContent || "")
      .replace(/\r\n/g, "\n")
      .replace(/[ \t]+/g, " ")
      .replace(/\n[ \t]+/g, "\n")
      .replace(/\n{3,}/g, "\n\n")
      .trim();
  }
  const textTruncated = rawText.length > MAX_TEXT_CHARS;
  const text = textTruncated ? rawText.slice(0, MAX_TEXT_CHARS) : rawText;

  return {
    url: window.location.href || "",
    title: document.title || "",
    scroll_y: Math.round(window.scrollY || 0),
    scroll_height: Math.round(document.documentElement?.scrollHeight || document.body?.scrollHeight || 0),
    viewport_height: Math.round(window.innerHeight || 0),
    elements,
    total_elements: totalElements,
    text,
    text_truncated: textTruncated,
  };
})()"#;

/// Resolve a `@eN` ref (from the latest `snapshot`) or a CSS selector, scroll
/// the element into the viewport center, and return its clickable viewport
/// coordinates and basic metadata.
pub fn locate_target_script(ref_id: Option<&str>, selector: Option<&str>) -> String {
    let ref_json = serde_json::to_string(&ref_id).unwrap_or_else(|_| "null".to_string());
    let sel_json = serde_json::to_string(&selector).unwrap_or_else(|_| "null".to_string());
    format!(
        r#"(() => {{
  const refId = {ref_json};
  const selector = {sel_json};
  let el = null;
  if (refId) {{
    const map = window.__pigBrowserRefs;
    const key = refId.startsWith("@") ? refId : `@${{refId}}`;
    el = map && map.get ? map.get(key) : null;
    if (!el) return {{ error: `Element ref ${{key}} not found. Run snapshot first to refresh element refs.` }};
    if (!el.isConnected) return {{ error: `Element ref ${{key}} is detached from the DOM. Run snapshot to refresh refs.` }};
  }} else if (selector) {{
    try {{
      el = document.querySelector(selector);
    }} catch (err) {{
      return {{ error: `Invalid CSS selector ${{selector}}: ${{err}}` }};
    }}
    if (!el) return {{ error: `No element matched selector: ${{selector}}` }};
  }} else {{
    return {{ error: "Provide either `ref` (e.g. \"@e1\") or `selector`." }};
  }}
  el.scrollIntoView({{ block: "center", inline: "center", behavior: "instant" }});
  const rect = el.getBoundingClientRect();
  if (rect.width <= 0 || rect.height <= 0) {{
    return {{ error: "Target element is not visible (zero bounding box)." }};
  }}
  const x = Math.max(1, Math.min(window.innerWidth - 1, rect.left + rect.width / 2));
  const y = Math.max(1, Math.min(window.innerHeight - 1, rect.top + rect.height / 2));
  return {{
    x,
    y,
    tag: el.tagName.toLowerCase(),
    text: String(el.innerText || el.value || el.getAttribute("aria-label") || "").replace(/\s+/g, " ").trim().slice(0, 80)
  }};
}})()"#
    )
}

/// Select an `<option>` inside a `<select>` element matching `value` by option
/// value or trimmed visible label, dispatching native `input` and `change` events.
pub fn select_option_script(
    ref_id: Option<&str>,
    selector: Option<&str>,
    value: &str,
) -> String {
    let ref_json = serde_json::to_string(&ref_id).unwrap_or_else(|_| "null".to_string());
    let sel_json = serde_json::to_string(&selector).unwrap_or_else(|_| "null".to_string());
    let val_json = serde_json::to_string(value).unwrap_or_else(|_| "\"\"".to_string());
    format!(
        r#"(() => {{
  const refId = {ref_json};
  const selector = {sel_json};
  const wanted = {val_json};
  let el = null;
  if (refId) {{
    const map = window.__pigBrowserRefs;
    const key = refId.startsWith("@") ? refId : `@${{refId}}`;
    el = map && map.get ? map.get(key) : null;
    if (!el) return {{ error: `Element ref ${{key}} not found. Run snapshot first to refresh element refs.` }};
    if (!el.isConnected) return {{ error: `Element ref ${{key}} is detached from the DOM. Run snapshot to refresh refs.` }};
  }} else if (selector) {{
    try {{ el = document.querySelector(selector); }} catch (err) {{ return {{ error: `Invalid CSS selector ${{selector}}: ${{err}}` }}; }}
    if (!el) return {{ error: `No element matched selector: ${{selector}}` }};
  }} else {{
    return {{ error: "Provide either `ref` or `selector` for `select`." }};
  }}
  if (el.tagName !== "SELECT") {{
    return {{ error: `Target element <${{el.tagName.toLowerCase()}}> is not a <select> dropdown.` }};
  }}
  const options = Array.from(el.options || []);
  const match = options.find((opt) => opt.value === wanted)
    || options.find((opt) => (opt.text || "").trim() === wanted)
    || options.find((opt) => (opt.text || "").trim().toLowerCase() === wanted.toLowerCase());
  if (!match) {{
    const available = options.slice(0, 20).map((o) => `${{o.value}} (${{(o.text || "").trim()}})`).join(", ");
    return {{ error: `Option ${{JSON.stringify(wanted)}} not found. Available: ${{available}}` }};
  }}
  el.value = match.value;
  el.dispatchEvent(new Event("input", {{ bubbles: true }}));
  el.dispatchEvent(new Event("change", {{ bubbles: true }}));
  return {{
    value: match.value,
    label: (match.text || "").trim()
  }};
}})()"#
    )
}

/// Probe whether target text or a visible element selector/ref is present on
/// the current page (used by `wait_for`).
pub fn wait_probe_script(
    text: Option<&str>,
    selector: Option<&str>,
    ref_id: Option<&str>,
) -> String {
    let text_json = serde_json::to_string(&text).unwrap_or_else(|_| "null".to_string());
    let sel_json = serde_json::to_string(&selector).unwrap_or_else(|_| "null".to_string());
    let ref_json = serde_json::to_string(&ref_id).unwrap_or_else(|_| "null".to_string());
    format!(
        r#"(() => {{
  const wantedText = {text_json};
  const selector = {sel_json};
  const refId = {ref_json};
  const visible = (el) => {{
    if (!el || !el.isConnected) return false;
    const style = window.getComputedStyle(el);
    if (!style || style.display === "none" || style.visibility === "hidden" || parseFloat(style.opacity) === 0) return false;
    const r = el.getBoundingClientRect();
    return r.width > 0 && r.height > 0;
  }};
  let elOk = true;
  if (refId) {{
    const map = window.__pigBrowserRefs;
    const key = refId.startsWith("@") ? refId : `@${{refId}}`;
    elOk = visible(map && map.get ? map.get(key) : null);
  }} else if (selector) {{
    try {{
      elOk = visible(document.querySelector(selector));
    }} catch (err) {{
      return {{ error: `Invalid CSS selector ${{selector}}: ${{err}}` }};
    }}
  }}
  let textOk = true;
  if (wantedText) {{
    const bodyText = (document.body?.innerText || document.documentElement?.textContent || "");
    textOk = bodyText.includes(wantedText);
  }}
  return {{ matched: elOk && textOk, url: window.location.href || "" }};
}})()"#
    )
}
