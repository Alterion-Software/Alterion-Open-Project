//! The colours a scene names, by theme token.
//!
//! A scene never carries a colour, only the name of one, so the same scene
//! draws in the light and the dark palette, and a web page can map the names
//! onto its own CSS custom properties. The names are the desktop theme's, the
//! CSS names it was first written with: `Token::BarCritical` is
//! `--bar-critical`. [`DEFAULTS`] holds each token's value in both palettes,
//! as the desktop application ships them.
//!
//! A plan can also carry colours of its own (a bar style row's colour, the
//! nonworking time colour of the Timescale dialog). Those are passed through
//! as the plan wrote them, next to the token that stands in for them when the
//! plan leaves them empty.

use serde::{Deserialize, Serialize};

macro_rules! tokens {
    ($($variant:ident = $name:literal, $dark:literal, $light:literal;)*) => {
        /// A colour of the theme, by its role.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
        pub enum Token {
            $(#[serde(rename = $name)] $variant,)*
        }

        impl Token {
            /// Every token, in the order the theme declares them.
            pub const ALL: &'static [Token] = &[$(Token::$variant,)*];

            /// The token's CSS name, without the leading dashes.
            pub fn name(self) -> &'static str {
                match self {
                    $(Token::$variant => $name,)*
                }
            }
        }

        /// Each token with its dark and its light value, as CSS colours.
        pub const DEFAULTS: &[(Token, &str, &str)] = &[$((Token::$variant, $dark, $light),)*];
    };
}

tokens! {
    Bg = "bg", "#0d0f10", "#eaefef";
    Surface = "surface", "#131718", "#ffffff";
    Surface2 = "surface-2", "#0d1a1a", "#f2f7f7";
    Surface3 = "surface-3", "#171d1e", "#f7fafa";
    Surface4 = "surface-4", "#1b2223", "#ffffff";
    Accent = "accent", "#81b5b5", "#2f5f5e";
    AccentBright = "accent-bright", "#a5d3d3", "#1e4746";
    OnAccent = "on-accent", "#0b1414", "#f4f8f8";
    OnBar = "on-bar", "#f2f7f7", "#f2f7f7";
    AccentDim = "accent-dim", "rgba(129, 181, 181, 0.14)", "rgba(47, 95, 94, 0.10)";
    AccentLine = "accent-line", "rgba(129, 181, 181, 0.42)", "rgba(47, 95, 94, 0.38)";
    Contextual = "contextual", "#8aa2c4", "#45699b";
    Line = "line", "#27302f", "#d2dedd";
    LineSoft = "line-soft", "#1d2425", "#e6eded";
    Ink = "ink", "#d8e7e8", "#10201f";
    InkSoft = "ink-soft", "#8fafaf", "#4a6362";
    InkFaint = "ink-faint", "#5f7676", "#7b9291";
    Hover = "hover", "rgba(216, 231, 232, 0.065)", "rgba(16, 32, 31, 0.055)";
    Pressed = "pressed", "rgba(216, 231, 232, 0.12)", "rgba(16, 32, 31, 0.10)";
    Selection = "selection", "rgba(129, 181, 181, 0.17)", "rgba(47, 95, 94, 0.13)";
    SelectionLine = "selection-line", "rgba(129, 181, 181, 0.55)", "rgba(47, 95, 94, 0.5)";
    Focus = "focus", "#81b5b5", "#2f5f5e";
    GridLine = "grid-line", "#27302f", "#d2dedd";
    GridHeader = "grid-header", "#171d1e", "#f2f7f7";
    Nonworking = "nonworking", "rgba(216, 231, 232, 0.032)", "rgba(16, 32, 31, 0.038)";
    Bar = "bar", "#3f7d7d", "#4b8b8b";
    BarEdge = "bar-edge", "#6aadad", "#2f5f5e";
    BarProgress = "bar-progress", "#a5d3d3", "#1e4746";
    BarCritical = "bar-critical", "#9d474d", "#b3565c";
    BarCriticalEdge = "bar-critical-edge", "#d9636a", "#8b393f";
    BarProgressCritical = "bar-progress-critical", "#e79aa0", "#7a2f34";
    BarSummary = "bar-summary", "#cfe3e3", "#20403f";
    BarInactive = "bar-inactive", "#414c4c", "#b9c6c6";
    Baseline = "baseline", "#6b7f7f", "#8aa3a2";
    Slack = "slack", "#4d6060", "#a9bdbc";
    Today = "today", "#d9636a", "#b3565c";
    LinkArrow = "link-arrow", "#7e9a9a", "#6d8786";
    Danger = "danger", "#d9636a", "#ac5157";
    DangerBg = "danger-bg", "rgba(217, 99, 106, 0.12)", "rgba(172, 81, 87, 0.10)";
    Warn = "warn", "#d9b06a", "#9d6f16";
}

/// A colour as a scene gives it: a theme token, a token at a share of its
/// opacity, or a colour the plan itself set, with the token to fall back on
/// when the plan's colour cannot be read.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Paint {
    Token(Token),
    Faded { token: Token, alpha: f32 },
    Plan { plan: String, fallback: Token },
}

impl Paint {
    /// The plan's colour where it set one, the token where it did not.
    pub fn plan(colour: &str, fallback: Token) -> Paint {
        if colour.trim().is_empty() { Paint::Token(fallback) } else { Paint::Plan { plan: colour.to_string(), fallback } }
    }
}

impl From<Token> for Paint {
    fn from(token: Token) -> Self {
        Paint::Token(token)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_token_has_both_palettes_and_serialises_by_its_css_name() {
        assert_eq!(Token::ALL.len(), DEFAULTS.len());
        assert_eq!(serde_json::to_string(&Token::BarCriticalEdge).unwrap(), "\"bar-critical-edge\"");
        for (token, dark, light) in DEFAULTS {
            assert_eq!(serde_json::to_string(token).unwrap(), format!("\"{}\"", token.name()));
            assert!(!dark.is_empty() && !light.is_empty());
        }
    }
}
