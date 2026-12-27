//! コードブロックの配色。syntect 付属の配色のうち、背景に対して薄すぎる色を読める濃さに直して使う

use crate::themes::CodeTheme;
use std::sync::LazyLock;
use syntect::highlighting::{Color, Theme, ThemeSet};

/// WCAG 2.1 AA は 4.5:1。資料テーマがコードの背景色を少し変えていても下回らないよう余裕を持たせる
const MIN_CONTRAST: f64 = 5.2;

struct CodeThemes {
    light: Theme,
    dark: Theme,
}

static CODE_THEMES: LazyLock<CodeThemes> = LazyLock::new(|| {
    let mut themes = ThemeSet::load_defaults().themes;
    let mut take = |name: &str| readable(themes.remove(name).unwrap_or_default());
    CodeThemes {
        light: take("InspiredGitHub"),
        dark: take("base16-ocean.dark"),
    }
});

pub fn code_highlight_theme(code_theme: CodeTheme) -> &'static Theme {
    match code_theme {
        CodeTheme::Light => &CODE_THEMES.light,
        CodeTheme::Dark => &CODE_THEMES.dark,
    }
}

fn luminance(c: Color) -> f64 {
    let channel = |v: u8| {
        let v = f64::from(v) / 255.0;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * channel(c.r) + 0.7152 * channel(c.g) + 0.0722 * channel(c.b)
}

fn contrast(a: Color, b: Color) -> f64 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// 色合いを保ったまま、必要なコントラストになるまで白（暗い背景）または黒（明るい背景）へ近づける
fn readable_color(color: Color, background: Color) -> Color {
    let target = if luminance(background) < 0.18 {
        255.0
    } else {
        0.0
    };
    let mix = |v: u8, t: f64| (f64::from(v) + (target - f64::from(v)) * t).round() as u8;
    (0..=50)
        .map(|step| {
            let t = f64::from(step) / 50.0;
            Color {
                r: mix(color.r, t),
                g: mix(color.g, t),
                b: mix(color.b, t),
                a: color.a,
            }
        })
        .find(|c| contrast(*c, background) >= MIN_CONTRAST)
        .unwrap_or(Color {
            r: target as u8,
            g: target as u8,
            b: target as u8,
            a: color.a,
        })
}

fn readable(mut theme: Theme) -> Theme {
    let background = theme.settings.background.unwrap_or(Color::WHITE);
    theme.settings.foreground = theme
        .settings
        .foreground
        .map(|c| readable_color(c, background));
    for item in &mut theme.scopes {
        let own_background = item.style.background.unwrap_or(background);
        item.style.foreground = item
            .style
            .foreground
            .map(|c| readable_color(c, own_background));
    }
    theme
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_code_color_is_readable() {
        for code_theme in [CodeTheme::Light, CodeTheme::Dark] {
            let theme = code_highlight_theme(code_theme);
            let background = theme.settings.background.unwrap();
            assert!(!theme.scopes.is_empty());
            for item in &theme.scopes {
                if let Some(fg) = item.style.foreground {
                    let bg = item.style.background.unwrap_or(background);
                    assert!(contrast(fg, bg) >= 4.5, "{:?} {:?}", item.scope, fg);
                }
            }
        }
    }
}
