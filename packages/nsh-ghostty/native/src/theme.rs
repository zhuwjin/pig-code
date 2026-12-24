//! Built-in terminal color themes and 256-color palette utilities.

use nsh_core::prelude::*;

/// Built-in terminal color theme preset.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PropEnum)]
pub enum TerminalThemeName {
    /// Follow the host system appearance (`ghostty-dark` in dark mode, `ghostty-light` in light mode).
    #[default]
    Auto,
    /// Ghostty's signature dark theme.
    #[prop(rename = "ghostty-dark")]
    GhosttyDark,
    /// Clean light theme tuned for high contrast.
    #[prop(rename = "ghostty-light")]
    GhosttyLight,
    /// Tokyo Night dark color scheme.
    #[prop(rename = "tokyo-night")]
    TokyoNight,
    /// Catppuccin Mocha pastel dark color scheme.
    #[prop(rename = "catppuccin-mocha")]
    CatppuccinMocha,
    /// Solarized Dark precision color scheme.
    #[prop(rename = "solarized-dark")]
    SolarizedDark,
    /// Solarized Light precision color scheme.
    #[prop(rename = "solarized-light")]
    SolarizedLight,
    /// Gruvbox Dark retro warm color scheme.
    #[prop(rename = "gruvbox-dark")]
    GruvboxDark,
}

/// An 8-bit sRGB color triple `(r, g, b)`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    /// Construct an `Rgb` color from a 24-bit `0xRRGGBB` hex literal.
    pub const fn from_hex_u32(hex: u32) -> Self {
        Self(
            ((hex >> 16) & 0xff) as u8,
            ((hex >> 8) & 0xff) as u8,
            (hex & 0xff) as u8,
        )
    }

    /// Convert this opaque RGB color to NSH's [`Hsla`].
    pub const fn to_hsla(self) -> Hsla {
        let packed = ((self.0 as u32) << 16) | ((self.1 as u32) << 8) | (self.2 as u32);
        nsh_core::color::rgb(packed).to_hsla()
    }

    /// Convert this RGB color to [`Hsla`] with an explicit opacity in `0.0..=1.0`.
    pub fn to_hsla_alpha(self, alpha: f32) -> Hsla {
        self.to_hsla().alpha(alpha)
    }

    /// Format this color as a lowercase `#rrggbb` hex string.
    pub fn to_hex(self) -> String {
        format!("#{:02x}{:02x}{:02x}", self.0, self.1, self.2)
    }

    /// Parse a `#rgb`, `#rrggbb`, `rgb:r/g/b`, CSS, or X11 named color string into an `Rgb`.
    pub fn parse(input: &str) -> Option<Self> {
        let s = input.trim();
        if s.is_empty() {
            return None;
        }
        if let Some(rest) = s.strip_prefix("rgb:") {
            let mut parts = rest.split('/');
            let r = parse_x11_channel(parts.next()?)?;
            let g = parse_x11_channel(parts.next()?)?;
            let b = parse_x11_channel(parts.next()?)?;
            if parts.next().is_some() {
                return None;
            }
            return Some(Self(r, g, b));
        }
        if let Some(color) = nsh_core::Color::parse(s) {
            let rgba = nsh_core::Rgba::from(color);
            return Some(Self(
                (rgba.r.clamp(0.0, 1.0) * 255.0).round() as u8,
                (rgba.g.clamp(0.0, 1.0) * 255.0).round() as u8,
                (rgba.b.clamp(0.0, 1.0) * 255.0).round() as u8,
            ));
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Ok(vt_rgb) = ghostty_vt::style::RgbColor::parse(s) {
            return Some(Self(vt_rgb.r, vt_rgb.g, vt_rgb.b));
        }
        parse_named_color_fallback(s)
    }
}

fn parse_named_color_fallback(name: &str) -> Option<Rgb> {
    let key: String = name
        .chars()
        .filter(|c| !c.is_ascii_whitespace())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    let hex = match key.as_str() {
        "black" => 0x000000,
        "white" => 0xffffff,
        "red" => 0xff0000,
        "green" => 0x008000,
        "lime" => 0x00ff00,
        "blue" => 0x0000ff,
        "yellow" => 0xffff00,
        "cyan" | "aqua" => 0x00ffff,
        "magenta" | "fuchsia" => 0xff00ff,
        "silver" => 0xc0c0c0,
        "gray" | "grey" => 0x808080,
        "darkgray" | "darkgrey" => 0xa9a9a9,
        "lightgray" | "lightgrey" => 0xd3d3d3,
        "maroon" => 0x800000,
        "olive" => 0x808000,
        "purple" => 0x800080,
        "teal" => 0x008080,
        "navy" => 0x000080,
        "orange" => 0xffa500,
        "orangered" => 0xff4500,
        "tomato" => 0xff6347,
        "coral" => 0xff7f50,
        "crimson" => 0xdc143c,
        "salmon" => 0xfa8072,
        "pink" => 0xffc0cb,
        "hotpink" => 0xff69b4,
        "gold" => 0xffd700,
        "khaki" => 0xf0e68c,
        "indigo" => 0x4b0082,
        "violet" => 0xee82ee,
        "rebeccapurple" => 0x663399,
        "turquoise" => 0x40e0d0,
        "skyblue" => 0x87ceeb,
        "steelblue" => 0x4682b4,
        "cornflowerblue" => 0x6495ed,
        "dodgerblue" => 0x1e90ff,
        "slategray" | "slategrey" => 0x708090,
        "darkslategray" | "darkslategrey" => 0x2f4f4f,
        _ => return None,
    };
    Some(Rgb::from_hex_u32(hex))
}

fn parse_x11_channel(hex: &str) -> Option<u8> {
    if hex.is_empty() || hex.len() > 4 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let val = u16::from_str_radix(hex, 16).ok()?;
    let scaled = match hex.len() {
        1 => (val as u32 * 0xff) / 0xf,
        2 => val as u32,
        3 => (val as u32 * 0xff) / 0xfff,
        4 => (val as u32 * 0xff) / 0xffff,
        _ => return None,
    };
    Some(scaled as u8)
}

/// Complete resolved color palette for a terminal surface.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TerminalTheme {
    /// Default text foreground color.
    pub foreground: Rgb,
    /// Default surface background color.
    pub background: Rgb,
    /// Default cursor color.
    pub cursor: Rgb,
    /// Selection highlight fill color.
    pub selection_bg: Rgb,
    /// Optional explicit foreground color for selected text.
    pub selection_fg: Option<Rgb>,
    /// Background color for non-active search matches.
    pub search_match_bg: Rgb,
    /// Background color for the currently focused search match.
    pub search_active_bg: Rgb,
    /// Full 256-entry indexed terminal color palette (0..16 ANSI, 16..232 cube, 232..256 grayscale).
    pub palette: [Rgb; 256],
}

impl Default for TerminalTheme {
    fn default() -> Self {
        Self::from_name(TerminalThemeName::GhosttyDark, true)
    }
}

impl TerminalTheme {
    /// Build a full 256-color [`TerminalTheme`] from a preset name and dark-mode flag.
    pub fn from_name(name: TerminalThemeName, dark: bool) -> Self {
        let resolved = match name {
            TerminalThemeName::Auto => {
                if dark {
                    TerminalThemeName::GhosttyDark
                } else {
                    TerminalThemeName::GhosttyLight
                }
            }
            other => other,
        };

        match resolved {
            TerminalThemeName::Auto | TerminalThemeName::GhosttyDark => Self::new(
                Rgb::from_hex_u32(0xd8dee9),
                Rgb::from_hex_u32(0x161922),
                Rgb::from_hex_u32(0x88c0d0),
                Rgb::from_hex_u32(0x364461),
                None,
                Rgb::from_hex_u32(0x5c4b1e),
                Rgb::from_hex_u32(0xd08770),
                [
                    Rgb::from_hex_u32(0x282c34),
                    Rgb::from_hex_u32(0xe06c75),
                    Rgb::from_hex_u32(0x98c379),
                    Rgb::from_hex_u32(0xe5c07b),
                    Rgb::from_hex_u32(0x61afef),
                    Rgb::from_hex_u32(0xc678dd),
                    Rgb::from_hex_u32(0x56b6c2),
                    Rgb::from_hex_u32(0xabb2bf),
                    Rgb::from_hex_u32(0x5c6370),
                    Rgb::from_hex_u32(0xff7a85),
                    Rgb::from_hex_u32(0xb5e890),
                    Rgb::from_hex_u32(0xffd68a),
                    Rgb::from_hex_u32(0x7cc4ff),
                    Rgb::from_hex_u32(0xdf95f5),
                    Rgb::from_hex_u32(0x70d7e3),
                    Rgb::from_hex_u32(0xffffff),
                ],
            ),
            TerminalThemeName::GhosttyLight => Self::new(
                Rgb::from_hex_u32(0x24292f),
                Rgb::from_hex_u32(0xf8f9fb),
                Rgb::from_hex_u32(0x0969da),
                Rgb::from_hex_u32(0xc7dffb),
                None,
                Rgb::from_hex_u32(0xfae596),
                Rgb::from_hex_u32(0xf59e0b),
                [
                    Rgb::from_hex_u32(0x24292f),
                    Rgb::from_hex_u32(0xcf222e),
                    Rgb::from_hex_u32(0x116329),
                    Rgb::from_hex_u32(0x9a6700),
                    Rgb::from_hex_u32(0x0969da),
                    Rgb::from_hex_u32(0x8250df),
                    Rgb::from_hex_u32(0x1b7c83),
                    Rgb::from_hex_u32(0x6e7781),
                    Rgb::from_hex_u32(0x57606a),
                    Rgb::from_hex_u32(0xa40e26),
                    Rgb::from_hex_u32(0x1a7f37),
                    Rgb::from_hex_u32(0xbf8700),
                    Rgb::from_hex_u32(0x218bff),
                    Rgb::from_hex_u32(0xa475f9),
                    Rgb::from_hex_u32(0x3192aa),
                    Rgb::from_hex_u32(0x8c959f),
                ],
            ),
            TerminalThemeName::TokyoNight => Self::new(
                Rgb::from_hex_u32(0xc0caf5),
                Rgb::from_hex_u32(0x1a1b26),
                Rgb::from_hex_u32(0xc0caf5),
                Rgb::from_hex_u32(0x33467c),
                None,
                Rgb::from_hex_u32(0x3d59a1),
                Rgb::from_hex_u32(0xff9e64),
                [
                    Rgb::from_hex_u32(0x15161e),
                    Rgb::from_hex_u32(0xf7768e),
                    Rgb::from_hex_u32(0x9ece6a),
                    Rgb::from_hex_u32(0xe0af68),
                    Rgb::from_hex_u32(0x7aa2f7),
                    Rgb::from_hex_u32(0xbb9af7),
                    Rgb::from_hex_u32(0x7dcfff),
                    Rgb::from_hex_u32(0xa9b1d6),
                    Rgb::from_hex_u32(0x414868),
                    Rgb::from_hex_u32(0xf7768e),
                    Rgb::from_hex_u32(0x9ece6a),
                    Rgb::from_hex_u32(0xe0af68),
                    Rgb::from_hex_u32(0x7aa2f7),
                    Rgb::from_hex_u32(0xbb9af7),
                    Rgb::from_hex_u32(0x7dcfff),
                    Rgb::from_hex_u32(0xc0caf5),
                ],
            ),
            TerminalThemeName::CatppuccinMocha => Self::new(
                Rgb::from_hex_u32(0xcdd6f4),
                Rgb::from_hex_u32(0x1e1e2e),
                Rgb::from_hex_u32(0xf5e0dc),
                Rgb::from_hex_u32(0x45475a),
                None,
                Rgb::from_hex_u32(0x585b70),
                Rgb::from_hex_u32(0xfab387),
                [
                    Rgb::from_hex_u32(0x45475a),
                    Rgb::from_hex_u32(0xf38ba8),
                    Rgb::from_hex_u32(0xa6e3a1),
                    Rgb::from_hex_u32(0xf9e2af),
                    Rgb::from_hex_u32(0x89b4fa),
                    Rgb::from_hex_u32(0xf5c2e7),
                    Rgb::from_hex_u32(0x94e2d5),
                    Rgb::from_hex_u32(0xbac2de),
                    Rgb::from_hex_u32(0x585b70),
                    Rgb::from_hex_u32(0xf38ba8),
                    Rgb::from_hex_u32(0xa6e3a1),
                    Rgb::from_hex_u32(0xf9e2af),
                    Rgb::from_hex_u32(0x89b4fa),
                    Rgb::from_hex_u32(0xf5c2e7),
                    Rgb::from_hex_u32(0x94e2d5),
                    Rgb::from_hex_u32(0xa6adc8),
                ],
            ),
            TerminalThemeName::SolarizedDark => Self::new(
                Rgb::from_hex_u32(0x839496),
                Rgb::from_hex_u32(0x002b36),
                Rgb::from_hex_u32(0x93a1a1),
                Rgb::from_hex_u32(0x073642),
                Some(Rgb::from_hex_u32(0x93a1a1)),
                Rgb::from_hex_u32(0x586e75),
                Rgb::from_hex_u32(0xcb4b16),
                [
                    Rgb::from_hex_u32(0x073642),
                    Rgb::from_hex_u32(0xdc322f),
                    Rgb::from_hex_u32(0x859900),
                    Rgb::from_hex_u32(0xb58900),
                    Rgb::from_hex_u32(0x268bd2),
                    Rgb::from_hex_u32(0xd33682),
                    Rgb::from_hex_u32(0x2aa198),
                    Rgb::from_hex_u32(0xeee8d5),
                    Rgb::from_hex_u32(0x002b36),
                    Rgb::from_hex_u32(0xcb4b16),
                    Rgb::from_hex_u32(0x586e75),
                    Rgb::from_hex_u32(0x657b83),
                    Rgb::from_hex_u32(0x839496),
                    Rgb::from_hex_u32(0x6c71c4),
                    Rgb::from_hex_u32(0x93a1a1),
                    Rgb::from_hex_u32(0xfdf6e3),
                ],
            ),
            TerminalThemeName::SolarizedLight => Self::new(
                Rgb::from_hex_u32(0x657b83),
                Rgb::from_hex_u32(0xfdf6e3),
                Rgb::from_hex_u32(0x586e75),
                Rgb::from_hex_u32(0xeee8d5),
                Some(Rgb::from_hex_u32(0x586e75)),
                Rgb::from_hex_u32(0xeee8d5),
                Rgb::from_hex_u32(0xcb4b16),
                [
                    Rgb::from_hex_u32(0x073642),
                    Rgb::from_hex_u32(0xdc322f),
                    Rgb::from_hex_u32(0x859900),
                    Rgb::from_hex_u32(0xb58900),
                    Rgb::from_hex_u32(0x268bd2),
                    Rgb::from_hex_u32(0xd33682),
                    Rgb::from_hex_u32(0x2aa198),
                    Rgb::from_hex_u32(0xeee8d5),
                    Rgb::from_hex_u32(0x002b36),
                    Rgb::from_hex_u32(0xcb4b16),
                    Rgb::from_hex_u32(0x586e75),
                    Rgb::from_hex_u32(0x657b83),
                    Rgb::from_hex_u32(0x839496),
                    Rgb::from_hex_u32(0x6c71c4),
                    Rgb::from_hex_u32(0x93a1a1),
                    Rgb::from_hex_u32(0xfdf6e3),
                ],
            ),
            TerminalThemeName::GruvboxDark => Self::new(
                Rgb::from_hex_u32(0xebdbb2),
                Rgb::from_hex_u32(0x282828),
                Rgb::from_hex_u32(0xebdbb2),
                Rgb::from_hex_u32(0x504945),
                None,
                Rgb::from_hex_u32(0x665c54),
                Rgb::from_hex_u32(0xfe8019),
                [
                    Rgb::from_hex_u32(0x282828),
                    Rgb::from_hex_u32(0xcc241d),
                    Rgb::from_hex_u32(0x98971a),
                    Rgb::from_hex_u32(0xd79921),
                    Rgb::from_hex_u32(0x458588),
                    Rgb::from_hex_u32(0xb16286),
                    Rgb::from_hex_u32(0x689d6a),
                    Rgb::from_hex_u32(0xa89984),
                    Rgb::from_hex_u32(0x928374),
                    Rgb::from_hex_u32(0xfb4934),
                    Rgb::from_hex_u32(0xb8bb26),
                    Rgb::from_hex_u32(0xfabd2f),
                    Rgb::from_hex_u32(0x83a598),
                    Rgb::from_hex_u32(0xd3869b),
                    Rgb::from_hex_u32(0x8ec07c),
                    Rgb::from_hex_u32(0xebdbb2),
                ],
            ),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn new(
        foreground: Rgb,
        background: Rgb,
        cursor: Rgb,
        selection_bg: Rgb,
        selection_fg: Option<Rgb>,
        search_match_bg: Rgb,
        search_active_bg: Rgb,
        ansi16: [Rgb; 16],
    ) -> Self {
        Self {
            foreground,
            background,
            cursor,
            selection_bg,
            selection_fg,
            search_match_bg,
            search_active_bg,
            palette: build_palette_256(&ansi16),
        }
    }

    /// Apply a parsed [`CustomThemePatch`] on top of this theme, returning a new theme.
    pub fn apply_patch(&self, patch: &CustomThemePatch) -> Self {
        let mut out = self.clone();
        if let Some(fg) = patch.foreground {
            out.foreground = fg;
        }
        if let Some(bg) = patch.background {
            out.background = bg;
        }
        if let Some(cursor) = patch.cursor {
            out.cursor = cursor;
        }
        if let Some(sel_bg) = patch.selection_bg {
            out.selection_bg = sel_bg;
        }
        if let Some(sel_fg) = patch.selection_fg {
            out.selection_fg = sel_fg;
        }
        if let Some(sm_bg) = patch.search_match_bg {
            out.search_match_bg = sm_bg;
        }
        if let Some(sa_bg) = patch.search_active_bg {
            out.search_active_bg = sa_bg;
        }
        for &(idx, color) in &patch.palette {
            out.palette[idx as usize] = color;
        }
        out
    }

    /// Parse a custom runtime theme JSON patch and overlay it onto this theme.
    ///
    /// Supported keys: `background`, `foreground`, `cursor`, `selectionBackground`,
    /// `selectionForeground` (string or `null`), `searchMatchBackground`,
    /// `searchActiveBackground`, and `palette` (array of color strings or object
    /// mapping `"0"`..`"255"` to color strings). Colors accept `#RGB`, `#RRGGBB`,
    /// `rgb:r/g/b`, CSS colors, and X11 color names.
    pub fn apply_custom_json(&self, json: &str) -> Result<Self, String> {
        let patch = CustomThemePatch::from_json(json)?;
        Ok(self.apply_patch(&patch))
    }
}

/// Partial runtime theme override parsed from JSON.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CustomThemePatch {
    /// Override for default text foreground color.
    pub foreground: Option<Rgb>,
    /// Override for default terminal background color.
    pub background: Option<Rgb>,
    /// Override for default cursor color.
    pub cursor: Option<Rgb>,
    /// Override for selection highlight fill color.
    pub selection_bg: Option<Rgb>,
    /// Override for selection foreground (`Some(None)` explicitly clears it).
    pub selection_fg: Option<Option<Rgb>>,
    /// Override for non-active search match background color.
    pub search_match_bg: Option<Rgb>,
    /// Override for active search match background color.
    pub search_active_bg: Option<Rgb>,
    /// Sparse list of `(palette_index, color)` overrides in `0..=255`.
    pub palette: Vec<(u8, Rgb)>,
}

impl CustomThemePatch {
    /// Parse a JSON object describing partial terminal theme overrides.
    pub fn from_json(json: &str) -> Result<Self, String> {
        let value: serde_json::Value =
            serde_json::from_str(json).map_err(|e| format!("invalid theme JSON: {e}"))?;
        let obj = value
            .as_object()
            .ok_or_else(|| "custom theme JSON must be an object".to_owned())?;

        let mut patch = Self::default();

        if let Some(v) = obj.get("foreground") {
            patch.foreground = Some(parse_json_color("foreground", v)?);
        }
        if let Some(v) = obj.get("background") {
            patch.background = Some(parse_json_color("background", v)?);
        }
        if let Some(v) = obj.get("cursor") {
            patch.cursor = Some(parse_json_color("cursor", v)?);
        }
        if let Some(v) = obj
            .get("selectionBackground")
            .or_else(|| obj.get("selection_bg"))
            .or_else(|| obj.get("selectionBg"))
        {
            patch.selection_bg = Some(parse_json_color("selectionBackground", v)?);
        }
        if let Some(v) = obj
            .get("selectionForeground")
            .or_else(|| obj.get("selection_fg"))
            .or_else(|| obj.get("selectionFg"))
        {
            if v.is_null() {
                patch.selection_fg = Some(None);
            } else {
                patch.selection_fg = Some(Some(parse_json_color("selectionForeground", v)?));
            }
        }
        if let Some(v) = obj
            .get("searchMatchBackground")
            .or_else(|| obj.get("search_match_bg"))
        {
            patch.search_match_bg = Some(parse_json_color("searchMatchBackground", v)?);
        }
        if let Some(v) = obj
            .get("searchActiveBackground")
            .or_else(|| obj.get("search_active_bg"))
        {
            patch.search_active_bg = Some(parse_json_color("searchActiveBackground", v)?);
        }
        if let Some(pal) = obj.get("palette") {
            match pal {
                serde_json::Value::Array(items) => {
                    if items.len() > 256 {
                        return Err(format!(
                            "palette array has {} entries; maximum is 256",
                            items.len()
                        ));
                    }
                    for (idx, item) in items.iter().enumerate() {
                        if item.is_null() {
                            continue;
                        }
                        let color = parse_json_color(&format!("palette[{idx}]"), item)?;
                        patch.palette.push((idx as u8, color));
                    }
                }
                serde_json::Value::Object(map) => {
                    for (k, item) in map {
                        let idx: u8 = k
                            .trim()
                            .parse::<u16>()
                            .ok()
                            .and_then(|n| u8::try_from(n).ok())
                            .ok_or_else(|| {
                                format!("invalid palette index {k:?}: expected integer 0..=255")
                            })?;
                        let color = parse_json_color(&format!("palette.{k}"), item)?;
                        patch.palette.push((idx, color));
                    }
                }
                _ => {
                    return Err(
                        "palette must be an array of color strings or an object mapping index -> color"
                            .to_owned(),
                    );
                }
            }
        }

        Ok(patch)
    }
}

fn parse_json_color(field: &str, value: &serde_json::Value) -> Result<Rgb, String> {
    let raw = value
        .as_str()
        .ok_or_else(|| format!("theme field `{field}` must be a color string"))?;
    Rgb::parse(raw).ok_or_else(|| format!("invalid color {raw:?} for theme field `{field}`"))
}

/// Expand 16 ANSI colors into a standard 256-entry xterm color palette.
pub fn build_palette_256(ansi16: &[Rgb; 16]) -> [Rgb; 256] {
    let mut palette = [Rgb(0, 0, 0); 256];
    palette[..16].copy_from_slice(ansi16);

    // 6x6x6 color cube (indices 16..=231)
    const STEPS: [u8; 6] = [0x00, 0x5f, 0x87, 0xaf, 0xd7, 0xff];
    let mut idx = 16usize;
    for r in STEPS {
        for g in STEPS {
            for b in STEPS {
                palette[idx] = Rgb(r, g, b);
                idx += 1;
            }
        }
    }

    // 24-step grayscale ramp (indices 232..=255)
    for i in 0..24u8 {
        let v = 8 + i * 10;
        palette[232 + i as usize] = Rgb(v, v, v);
    }

    palette
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prop_enum_js_names_are_kebab_case() {
        use nsh_core::element::PropEnum;
        assert_eq!(TerminalThemeName::Auto.js_name(), "auto");
        assert_eq!(TerminalThemeName::GhosttyDark.js_name(), "ghostty-dark");
        assert_eq!(TerminalThemeName::GhosttyLight.js_name(), "ghostty-light");
        assert_eq!(TerminalThemeName::TokyoNight.js_name(), "tokyo-night");
        assert_eq!(
            TerminalThemeName::CatppuccinMocha.js_name(),
            "catppuccin-mocha"
        );
        assert_eq!(TerminalThemeName::SolarizedDark.js_name(), "solarized-dark");
        assert_eq!(
            TerminalThemeName::SolarizedLight.js_name(),
            "solarized-light"
        );
        assert_eq!(TerminalThemeName::GruvboxDark.js_name(), "gruvbox-dark");
    }

    #[test]
    fn rgb_conversions_roundtrip() {
        let color = Rgb(0x1a, 0x1b, 0x26);
        assert_eq!(color.to_hex(), "#1a1b26");
        let hsla = color.to_hsla();
        let packed = nsh_core::Color::from(hsla);
        assert_eq!(packed, nsh_core::Color::rgba(0x1a, 0x1b, 0x26, 0xff));
        assert_eq!(Rgb::parse("#1a1b26"), Some(color));
        assert_eq!(Rgb::parse("rgb:ff/80/00"), Some(Rgb(0xff, 0x80, 0x00)));
        assert_eq!(
            Rgb::parse("rgb:ffff/0000/8080"),
            Some(Rgb(0xff, 0x00, 0x80))
        );
    }

    #[test]
    fn auto_theme_follows_dark_flag() {
        assert_eq!(
            TerminalTheme::from_name(TerminalThemeName::Auto, true),
            TerminalTheme::from_name(TerminalThemeName::GhosttyDark, true)
        );
        assert_eq!(
            TerminalTheme::from_name(TerminalThemeName::Auto, false),
            TerminalTheme::from_name(TerminalThemeName::GhosttyLight, false)
        );
    }

    #[test]
    fn palette_256_cube_and_grayscale() {
        let theme = TerminalTheme::from_name(TerminalThemeName::TokyoNight, true);
        assert_eq!(theme.palette[16], Rgb(0, 0, 0));
        assert_eq!(theme.palette[196], Rgb(255, 0, 0));
        assert_eq!(theme.palette[231], Rgb(255, 255, 255));
        assert_eq!(theme.palette[232], Rgb(8, 8, 8));
        assert_eq!(theme.palette[255], Rgb(238, 238, 238));
    }

    #[test]
    fn custom_theme_json_applies_object_and_array_palettes_and_x11_names() {
        let base = TerminalTheme::from_name(TerminalThemeName::GhosttyDark, true);
        let patched = base
            .apply_custom_json(
                r##"{
                    "background": "#101218",
                    "foreground": "rebeccapurple",
                    "cursor": "rgb:ff/80/00",
                    "selectionBackground": "#223344",
                    "selectionForeground": "#ffffff",
                    "searchMatchBackground": "tomato",
                    "searchActiveBackground": "#0f0",
                    "palette": { "0": "#111111", "15": "cornflowerblue" }
                }"##,
            )
            .expect("valid custom theme json");
        assert_eq!(patched.background, Rgb(0x10, 0x12, 0x18));
        assert_eq!(patched.foreground, Rgb(0x66, 0x33, 0x99));
        assert_eq!(patched.cursor, Rgb(0xff, 0x80, 0x00));
        assert_eq!(patched.selection_bg, Rgb(0x22, 0x33, 0x44));
        assert_eq!(patched.selection_fg, Some(Rgb(0xff, 0xff, 0xff)));
        assert_eq!(patched.search_match_bg, Rgb(0xff, 0x63, 0x47));
        assert_eq!(patched.search_active_bg, Rgb(0x00, 0xff, 0x00));
        assert_eq!(patched.palette[0], Rgb(0x11, 0x11, 0x11));
        assert_eq!(patched.palette[15], Rgb(0x64, 0x95, 0xed));

        let arr = patched
            .apply_custom_json(
                r##"{ "selectionForeground": null, "palette": ["#010203", "#040506"] }"##,
            )
            .expect("array palette");
        assert_eq!(arr.selection_fg, None);
        assert_eq!(arr.palette[0], Rgb(0x01, 0x02, 0x03));
        assert_eq!(arr.palette[1], Rgb(0x04, 0x05, 0x06));

        assert!(base.apply_custom_json("not json").is_err());
        assert!(
            base.apply_custom_json(r#"{"background": "not-a-color"}"#)
                .is_err()
        );
        assert!(
            base.apply_custom_json(r##"{"palette": {"256": "#ffffff"}}"##)
                .is_err()
        );
    }
}
