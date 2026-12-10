//! The GUI's palette (DESIGN.md) in true colour, and the styles built from it.

use ratatui::style::{Color, Modifier, Style};

pub const BG: Color = Color::Rgb(17, 19, 23);
pub const PANEL: Color = Color::Rgb(24, 27, 32);
pub const BAR: Color = Color::Rgb(21, 24, 28);
pub const RAISED: Color = Color::Rgb(38, 43, 51);
pub const LINE: Color = Color::Rgb(58, 64, 74);
pub const TEXT: Color = Color::Rgb(230, 232, 235);
pub const TEXT_2: Color = Color::Rgb(201, 206, 212);
pub const MUTED: Color = Color::Rgb(148, 155, 165);
pub const FAINT: Color = Color::Rgb(125, 132, 142);
pub const ACCENT: Color = Color::Rgb(91, 156, 245);
pub const ON_ACCENT: Color = Color::Rgb(13, 15, 18);
pub const SELECT: Color = Color::Rgb(36, 56, 79);
pub const GOOD: Color = Color::Rgb(82, 194, 122);
pub const GOOD_BG: Color = Color::Rgb(21, 34, 26);
pub const WARN: Color = Color::Rgb(240, 180, 41);
pub const WARN_TEXT: Color = Color::Rgb(243, 212, 138);
pub const WARN_BG: Color = Color::Rgb(42, 36, 22);
pub const BAD: Color = Color::Rgb(239, 107, 107);
pub const BAD_BG: Color = Color::Rgb(45, 24, 24);
pub const FILL: Color = Color::Rgb(224, 160, 80);
pub const PROBE: Color = Color::Rgb(242, 210, 138);
pub const PROBE_DIM: Color = Color::Rgb(140, 124, 88);
pub const LEVEL: Color = Color::Rgb(93, 100, 112);
pub const PLAYHEAD: Color = Color::Rgb(245, 245, 245);

/// Donor colours, as in the GUI.
pub fn donor(i: usize) -> Color {
    const C: [Color; 4] =
        [Color::Rgb(63, 183, 166), Color::Rgb(179, 156, 242), Color::Rgb(232, 128, 160), Color::Rgb(160, 200, 90)];
    C[i % C.len()]
}

pub fn fg(c: Color) -> Style {
    Style::new().fg(c)
}

pub fn bold(c: Color) -> Style {
    Style::new().fg(c).add_modifier(Modifier::BOLD)
}

/// A key chip (footer, strip buttons).
pub fn chip() -> Style {
    Style::new().fg(TEXT_2).bg(RAISED)
}

/// The primary button.
pub fn primary() -> Style {
    Style::new().fg(ON_ACCENT).bg(ACCENT).add_modifier(Modifier::BOLD)
}
