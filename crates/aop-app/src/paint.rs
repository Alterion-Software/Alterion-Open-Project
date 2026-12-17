//! Theme tokens, as the scenes of `aop_core::view` name colours, turned into
//! the colours of the palette that is up.

use gpui::Hsla;

use aop_core::view::theme::{Paint, Token};

use crate::theme::{Colours, Palette};

/// A token's colour in this palette.
pub fn token(c: &Colours, token: Token) -> Hsla {
    match token {
        Token::Bg => c.bg,
        Token::Surface => c.surface,
        Token::Surface2 => c.surface_2,
        Token::Surface3 => c.surface_3,
        Token::Surface4 => c.surface_4,
        Token::Accent => c.accent,
        Token::AccentBright => c.accent_bright,
        Token::OnAccent => c.on_accent,
        Token::OnBar => c.on_bar,
        Token::AccentDim => c.accent_dim,
        Token::AccentLine => c.accent_line,
        Token::Contextual => c.contextual,
        Token::Line => c.line,
        Token::LineSoft => c.line_soft,
        Token::Ink => c.ink,
        Token::InkSoft => c.ink_soft,
        Token::InkFaint => c.ink_faint,
        Token::Hover => c.hover,
        Token::Pressed => c.pressed,
        Token::Selection => c.selection,
        Token::SelectionLine => c.selection_line,
        Token::Focus => c.focus,
        Token::GridLine => c.grid_line,
        Token::GridHeader => c.grid_header,
        Token::Nonworking => c.nonworking,
        Token::Bar => c.bar,
        Token::BarEdge => c.bar_edge,
        Token::BarProgress => c.bar_progress,
        Token::BarCritical => c.bar_critical,
        Token::BarCriticalEdge => c.bar_critical_edge,
        Token::BarProgressCritical => c.bar_progress_critical,
        Token::BarSummary => c.bar_summary,
        Token::BarInactive => c.bar_inactive,
        Token::Baseline => c.baseline,
        Token::Slack => c.slack,
        Token::Today => c.today,
        Token::LinkArrow => c.link_arrow,
        Token::Danger => c.danger,
        Token::DangerBg => c.danger_bg,
        Token::Warn => c.warn,
    }
}

/// A scene's paint: a token, a faded token, or the plan's own colour with a
/// token to fall back on.
pub fn paint(c: &Colours, palette: Palette, paint: &Paint) -> Hsla {
    match paint {
        Paint::Token(t) => token(c, *t),
        Paint::Faded { token: t, alpha } => token(c, *t).opacity(*alpha),
        Paint::Plan { plan, fallback } => palette.resolve(plan).unwrap_or_else(|| token(c, *fallback)),
    }
}
