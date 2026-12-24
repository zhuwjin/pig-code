//! [`nsh_base::TerminalEmulator`] implementation backed by `libghostty-vt`
//! on all native targets (and [`nsh_base::VtEmulator`] for `wasm32` crate
//! builds), plus the [`GhosttyProvider`] NSH component and context helpers.

use nsh_base::{
    TerminalCursor, TerminalEmulator, TerminalEmulatorEvent, TerminalEmulatorFactory, TerminalLine,
    TerminalModes, TerminalSize,
};
use nsh_core::prelude::*;

#[cfg(not(target_arch = "wasm32"))]
use ghostty_vt::{
    Event as VtEvent, Terminal, TerminalOptions,
    screen::{CellContentTag, CellWide},
    style::{StyleColor, Underline},
    terminal::{Mode, Point, PointCoordinate},
};
#[cfg(not(target_arch = "wasm32"))]
use nsh_base::{TerminalColor, TerminalRun, TerminalStyle};

/// A [`TerminalEmulator`] backed by Ghostty's `libghostty-vt` on all native
/// targets (macOS, iOS, Windows, Linux, HarmonyOS, Android) and
/// [`nsh_base::VtEmulator`] on `wasm32` (Web JS uses `ghostty-vt.wasm`).
pub struct GhosttyEmulator {
    #[cfg(not(target_arch = "wasm32"))]
    term: Terminal,
    #[cfg(not(target_arch = "wasm32"))]
    cols: u16,
    #[cfg(not(target_arch = "wasm32"))]
    rows: u16,
    #[cfg(target_arch = "wasm32")]
    inner: nsh_base::VtEmulator,
}

impl GhosttyEmulator {
    /// Create a new Ghostty-backed terminal emulator with screen `size` and
    /// `scrollback` lines of scrollback history.
    pub fn new(size: TerminalSize, scrollback: usize) -> Self {
        let cols = size.cols.max(1);
        let rows = size.rows.max(1);

        #[cfg(not(target_arch = "wasm32"))]
        {
            // Estimate a generous byte budget so `set_scrollback_max_lines` is
            // the governing cap while `scrollback == 0` cleanly disables history.
            let max_scrollback = if scrollback == 0 {
                0
            } else {
                scrollback.saturating_mul(1024).max(1_048_576)
            };
            let mut term = Terminal::new(TerminalOptions {
                cols,
                rows,
                max_scrollback,
            })
            .expect("libghostty-vt terminal allocation failed");
            let _ = term.set_scrollback_max_lines(Some(scrollback));
            Self { term, cols, rows }
        }

        #[cfg(target_arch = "wasm32")]
        {
            Self {
                inner: nsh_base::VtEmulator::new(TerminalSize::new(cols, rows), scrollback),
            }
        }
    }

    /// Return the current terminal dimensions in cells.
    pub fn size(&self) -> TerminalSize {
        #[cfg(not(target_arch = "wasm32"))]
        {
            TerminalSize::new(self.cols, self.rows)
        }
        #[cfg(target_arch = "wasm32")]
        {
            TerminalSize::default()
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn map_style_color(color: StyleColor) -> Option<TerminalColor> {
    match color {
        StyleColor::None => None,
        StyleColor::Palette(idx) => Some(TerminalColor::Indexed(idx.0)),
        StyleColor::Rgb(rgb) => Some(TerminalColor::Rgb(rgb.r, rgb.g, rgb.b)),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn push_run(runs: &mut Vec<TerminalRun>, text: &str, style: TerminalStyle) {
    if text.is_empty() {
        return;
    }
    if let Some(last) = runs.last_mut()
        && last.style == style
    {
        last.text.push_str(text);
        return;
    }
    runs.push(TerminalRun::new(text, style));
}

#[cfg(not(target_arch = "wasm32"))]
fn push_spaces(runs: &mut Vec<TerminalRun>, count: usize, style: TerminalStyle) {
    if count == 0 {
        return;
    }
    if let Some(last) = runs.last_mut()
        && last.style == style
    {
        last.text.reserve(count);
        for _ in 0..count {
            last.text.push(' ');
        }
        return;
    }
    runs.push(TerminalRun::new(" ".repeat(count), style));
}

impl TerminalEmulator for GhosttyEmulator {
    fn feed(&mut self, bytes: &[u8]) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.term.vt_write(bytes);
        }
        #[cfg(target_arch = "wasm32")]
        {
            self.inner.feed(bytes);
        }
    }

    fn resize(&mut self, size: TerminalSize) {
        let cols = size.cols.max(1);
        let rows = size.rows.max(1);
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.cols = cols;
            self.rows = rows;
            let _ = self.term.resize(cols, rows, 0, 0);
        }
        #[cfg(target_arch = "wasm32")]
        {
            self.inner.resize(TerminalSize::new(cols, rows));
        }
    }

    fn line_count(&self) -> usize {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.term.total_rows().unwrap_or(self.rows as usize)
        }
        #[cfg(target_arch = "wasm32")]
        {
            self.inner.line_count()
        }
    }

    fn line(&self, index: usize) -> TerminalLine {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let total = self.line_count();
            if index >= total {
                return TerminalLine::default();
            }
            let Ok(y) = u32::try_from(index) else {
                return TerminalLine::default();
            };

            let cols = self.term.cols().unwrap_or(self.cols);
            let default_style = TerminalStyle::default();
            let mut runs: Vec<TerminalRun> = Vec::new();
            let mut pending_default_spaces: usize = 0;
            let mut grapheme_stack = ['\0'; 16];
            let mut cell_buf = String::with_capacity(8);

            for x in 0..cols {
                let Ok(grid_ref) = self.term.grid_ref(Point::Screen(PointCoordinate { x, y }))
                else {
                    break;
                };
                let Ok(cell) = grid_ref.cell() else {
                    continue;
                };

                let wide = cell.wide().unwrap_or(CellWide::Narrow);
                if matches!(wide, CellWide::SpacerTail | CellWide::SpacerHead) {
                    continue;
                }

                let mut style = default_style;
                if cell.has_styling().unwrap_or(false)
                    && let Ok(gs) = grid_ref.style()
                {
                    style.fg = map_style_color(gs.fg_color);
                    style.bg = map_style_color(gs.bg_color);
                    style.bold = gs.bold;
                    style.dim = gs.faint;
                    style.italic = gs.italic;
                    style.underline = gs.underline != Underline::None;
                    style.strikethrough = gs.strikethrough;
                    style.inverse = gs.inverse;
                    style.hidden = gs.invisible;
                }

                cell_buf.clear();
                let mut is_space = false;
                match cell.content_tag().unwrap_or(CellContentTag::Codepoint) {
                    CellContentTag::BgColorPalette => {
                        if let Ok(idx) = cell.bg_color_palette() {
                            style.bg = Some(TerminalColor::Indexed(idx.0));
                        }
                        cell_buf.push(' ');
                        is_space = true;
                    }
                    CellContentTag::BgColorRgb => {
                        if let Ok(rgb) = cell.bg_color_rgb() {
                            style.bg = Some(TerminalColor::Rgb(rgb.r, rgb.g, rgb.b));
                        }
                        cell_buf.push(' ');
                        is_space = true;
                    }
                    CellContentTag::CodepointGrapheme => {
                        match grid_ref.graphemes(&mut grapheme_stack) {
                            Ok(len) if len > 0 => {
                                for &ch in &grapheme_stack[..len] {
                                    cell_buf.push(ch);
                                }
                            }
                            Err(ghostty_vt::Error::OutOfSpace { required }) => {
                                let mut heap = vec!['\0'; required];
                                if let Ok(len) = grid_ref.graphemes(&mut heap) {
                                    for &ch in &heap[..len] {
                                        cell_buf.push(ch);
                                    }
                                }
                            }
                            _ => {}
                        }
                        if cell_buf.is_empty() {
                            cell_buf.push(' ');
                            is_space = true;
                        }
                    }
                    CellContentTag::Codepoint => {
                        let cp = cell.codepoint().unwrap_or(0);
                        if cp == 0 || cp == u32::from(' ') {
                            cell_buf.push(' ');
                            is_space = true;
                        } else if let Some(ch) = char::from_u32(cp) {
                            cell_buf.push(ch);
                        } else {
                            cell_buf.push(' ');
                            is_space = true;
                        }
                    }
                }

                if is_space && wide == CellWide::Narrow && style == default_style {
                    pending_default_spaces += 1;
                } else {
                    if pending_default_spaces > 0 {
                        push_spaces(&mut runs, pending_default_spaces, default_style);
                        pending_default_spaces = 0;
                    }
                    push_run(&mut runs, &cell_buf, style);
                }
            }

            TerminalLine::new(runs)
        }

        #[cfg(target_arch = "wasm32")]
        {
            self.inner.line(index)
        }
    }

    fn cursor(&self) -> Option<TerminalCursor> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            if !self.term.is_cursor_visible().unwrap_or(true) {
                return None;
            }
            Some(self.cursor_position())
        }
        #[cfg(target_arch = "wasm32")]
        {
            self.inner.cursor()
        }
    }

    fn cursor_position(&self) -> TerminalCursor {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let mut cur = TerminalCursor::default();
            cur.col = self.term.cursor_x().unwrap_or(0);
            cur.row = self.term.cursor_y().unwrap_or(0);
            cur
        }
        #[cfg(target_arch = "wasm32")]
        {
            self.inner.cursor_position()
        }
    }

    fn take_events(&mut self) -> Vec<TerminalEmulatorEvent> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let mut out = Vec::new();
            for ev in self.term.events() {
                match ev {
                    VtEvent::TitleChanged(title) => out.push(TerminalEmulatorEvent::Title(title)),
                    VtEvent::Bell => out.push(TerminalEmulatorEvent::Bell),
                    VtEvent::PtyWrite(bytes) => out.push(TerminalEmulatorEvent::Reply(bytes)),
                    _ => {}
                }
            }
            out
        }
        #[cfg(target_arch = "wasm32")]
        {
            self.inner.take_events()
        }
    }

    fn modes(&self) -> TerminalModes {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let mut m = TerminalModes::default();
            m.application_cursor = self.term.mode(Mode::DECCKM).unwrap_or(false);
            m.bracketed_paste = self.term.mode(Mode::BRACKETED_PASTE).unwrap_or(false);
            m
        }
        #[cfg(target_arch = "wasm32")]
        {
            self.inner.modes()
        }
    }
}

/// Build an [`nsh_base::TerminalEmulatorFactory`] that creates [`GhosttyEmulator`] instances.
///
/// Pass this to `nsh_core::prelude::provide_context(...)` or call
/// [`provide_ghostty_emulator`] inside a component to upgrade all descendant
/// `nsh-base` `Terminal` views to `libghostty-vt`.
pub fn ghostty_emulator_factory() -> TerminalEmulatorFactory {
    TerminalEmulatorFactory::new(|size, scrollback| {
        Box::new(GhosttyEmulator::new(size, scrollback))
    })
}

/// Provide [`GhosttyEmulator`] in the current NSH reactive context so every
/// descendant `nsh-base` `Terminal` automatically uses Ghostty's VT engine.
pub fn provide_ghostty_emulator() {
    provide_context(ghostty_emulator_factory());
}

/// Props for [`GhosttyProvider`].
#[derive(Debug, Clone, PartialEq, Props)]
pub struct GhosttyProviderProps {
    /// Descendant views rendered within the Ghostty terminal emulator context.
    pub children: Prop<Children>,
}

/// Context provider component that installs [`GhosttyEmulator`] for all
/// descendant `nsh-base` `Terminal` views.
#[component]
pub fn GhosttyProvider(props: GhosttyProviderProps) -> impl IntoElement {
    provide_ghostty_emulator();
    view().flex_1().child(props.children)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emulator_basic_text_colors_wide_and_events() {
        let mut emu = GhosttyEmulator::new(TerminalSize::new(40, 5), 100);
        emu.feed(b"\x1b]2;Ghostty Test\x07\x1b[1;32mHi\x1b[0m \xe4\xb8\xad\xe6\x96\x87\x07");

        let line = emu.line(0);
        assert_eq!(line.text(), "Hi \u{4e2d}\u{6587}");
        assert!(line.runs.len() >= 2);
        assert!(line.runs[0].style.bold);

        let events = emu.take_events();
        assert!(events.contains(&TerminalEmulatorEvent::Title("Ghostty Test".into())));
        assert!(events.contains(&TerminalEmulatorEvent::Bell));
    }

    #[test]
    fn emulator_modes_and_cursor_visibility() {
        let mut emu = GhosttyEmulator::new(TerminalSize::new(20, 4), 10);
        assert!(emu.cursor().is_some());
        emu.feed(b"\x1b[?1h\x1b[?2004h\x1b[?25l");
        let modes = emu.modes();
        assert!(modes.application_cursor);
        assert!(modes.bracketed_paste);
        assert!(emu.cursor().is_none());
        emu.feed(b"\x1b[?25h");
        assert!(emu.cursor().is_some());
    }
}
