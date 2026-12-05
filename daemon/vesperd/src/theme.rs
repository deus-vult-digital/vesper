use vesper_common::protocol::OmarchyTheme;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

/// Resolves the active Omarchy theme for the household owner (or active desktop user).
pub fn load_active_omarchy_theme(owner_username: Option<&str>) -> OmarchyTheme {
    if let Some(base) = find_omarchy_state_dir(owner_username)
        && let Some(theme) = load_theme_from_dir(&base)
    {
        return theme;
    }
    OmarchyTheme::spritehawk_default()
}

/// Finds `<home>/.local/state/omarchy/current` for the owner or the most recently updated home dir.
fn find_omarchy_state_dir(owner_username: Option<&str>) -> Option<PathBuf> {
    if let Some(user) = owner_username
        && let Some(home) = home_dir_for_user(user)
    {
        let p = home.join(".local/state/omarchy/current");
        if p.join("theme/colors.toml").is_file() {
            return Some(p);
        }
    }

    // Fallback: scan /home/* for an Omarchy theme state dir, preferring most recently modified colors.toml.
    let mut best: Option<(std::time::SystemTime, PathBuf)> = None;
    if let Ok(entries) = fs::read_dir("/home") {
        for entry in entries.flatten() {
            let cur = entry.path().join(".local/state/omarchy/current");
            let colors = cur.join("theme/colors.toml");
            if let Ok(meta) = fs::metadata(&colors)
                && meta.is_file()
            {
                let mtime = meta.modified().unwrap_or(std::time::UNIX_EPOCH);
                if best.as_ref().is_none_or(|(t, _)| mtime > *t) {
                    best = Some((mtime, cur));
                }
            }
        }
    }
    best.map(|(_, p)| p)
}

fn home_dir_for_user(username: &str) -> Option<PathBuf> {
    let passwd = fs::read_to_string("/etc/passwd").ok()?;
    for line in passwd.lines() {
        let parts: Vec<&str> = line.split(':').collect();
        if parts.len() >= 6 && parts[0] == username {
            let dir = parts[5].trim();
            if !dir.is_empty() {
                return Some(PathBuf::from(dir));
            }
        }
    }
    None
}

pub fn load_theme_from_dir(current_dir: &Path) -> Option<OmarchyTheme> {
    let raw = fs::read_to_string(current_dir.join("theme/colors.toml")).ok()?;
    let name = fs::read_to_string(current_dir.join("theme.name"))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "omarchy".to_string());
    Some(parse_omarchy_colors_toml(&name, &raw))
}

/// Parses an Omarchy `colors.toml` into an `OmarchyTheme` preserving the 3-stop gradient style.
pub fn parse_omarchy_colors_toml(name: &str, raw: &str) -> OmarchyTheme {
    let mut map: HashMap<String, String> = HashMap::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = trimmed.split_once('=') {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim().trim_matches('"').trim_matches('\'').trim().to_string();
            if !key.is_empty() && !val.is_empty() {
                map.insert(key, val);
            }
        }
    }

    let get = |k: &str, fallback: &str| -> String {
        map.get(k)
            .filter(|v| is_hex_color(v))
            .cloned()
            .unwrap_or_else(|| fallback.to_string())
    };

    let mode = map
        .get("mode")
        .map(|m| m.to_ascii_lowercase())
        .filter(|m| m == "light" || m == "dark")
        .unwrap_or_else(|| {
            let bg_guess = get("background", "#09080a");
            if relative_luminance(&bg_guess) > 0.45 {
                "light".to_string()
            } else {
                "dark".to_string()
            }
        });

    let is_light = mode == "light";

    let bg = if is_light {
        get("background", "#eff1f5")
    } else {
        map.get("darker_background")
            .or_else(|| map.get("dark_background"))
            .or_else(|| map.get("background"))
            .filter(|v| is_hex_color(v))
            .cloned()
            .unwrap_or_else(|| "#09080a".to_string())
    };

    let panel = if is_light {
        get("dark_background", "#e3e4e8")
    } else {
        map.get("dark_background")
            .or_else(|| map.get("background"))
            .filter(|v| is_hex_color(v))
            .cloned()
            .unwrap_or_else(|| "#131113".to_string())
    };

    let surface = if is_light {
        "#ffffff".to_string()
    } else {
        get("background", "#181519")
    };

    let panel2 = if is_light {
        get("lighter_background", "#dce0e8")
    } else {
        get("lighter_background", "#1f1b20")
    };

    let fg = get("foreground", if is_light { "#1f2330" } else { "#f5f0ea" });
    let mute = map
        .get("light_foreground")
        .or_else(|| map.get("muted"))
        .filter(|v| is_hex_color(v))
        .cloned()
        .unwrap_or_else(|| if is_light { "#5c5f77" } else { "#aaa29b" }.to_string());
    let dim = map
        .get("muted")
        .or_else(|| map.get("dark_foreground"))
        .filter(|v| is_hex_color(v))
        .cloned()
        .unwrap_or_else(|| if is_light { "#8c8fa1" } else { "#7c746d" }.to_string());

    let accent = get("accent", "#ff5a1f");
    let (o1, o2, o3) = derive_gradient_stops(&accent, is_light);
    let on_accent = if relative_luminance(&o2) > 0.36 {
        "#141013".to_string()
    } else {
        "#fbf8f5".to_string()
    };

    let ok = get("green", if is_light { "#2d8a4e" } else { "#3ee07a" });
    let warn = get("yellow", if is_light { "#c87d14" } else { "#ffb020" });
    let danger = get("red", if is_light { "#d20f39" } else { "#ff4b5c" });
    let plan = get("magenta", "#8a7dff");

    OmarchyTheme {
        name: name.to_string(),
        mode,
        bg,
        panel,
        panel2,
        surface,
        fg,
        mute,
        dim,
        o1,
        o2,
        o3,
        on_accent,
        ok,
        warn,
        danger,
        plan,
    }
}

fn is_hex_color(s: &str) -> bool {
    let bytes = s.as_bytes();
    bytes.len() == 7 && bytes[0] == b'#' && bytes[1..].iter().all(|b| b.is_ascii_hexdigit())
}

fn parse_rgb(hex: &str) -> (u8, u8, u8) {
    if !is_hex_color(hex) {
        return (255, 90, 31);
    }
    let r = u8::from_str_radix(&hex[1..3], 16).unwrap_or(255);
    let g = u8::from_str_radix(&hex[3..5], 16).unwrap_or(90);
    let b = u8::from_str_radix(&hex[5..7], 16).unwrap_or(31);
    (r, g, b)
}

fn format_hex(r: u8, g: u8, b: u8) -> String {
    format!("#{r:02x}{g:02x}{b:02x}")
}

fn relative_luminance(hex: &str) -> f64 {
    let (r, g, b) = parse_rgb(hex);
    let lin = |c: u8| {
        let v = f64::from(c) / 255.0;
        if v <= 0.03928 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b)
}

/// Derives a cohesive 3-stop gradient anchored on the Omarchy theme's `accent`.
fn derive_gradient_stops(accent_hex: &str, is_light: bool) -> (String, String, String) {
    let (r, g, b) = parse_rgb(accent_hex);
    let (h, s, l) = rgb_to_hsl(r, g, b);

    // Subtle analog shift (-20deg brighter, 0deg accent, +20deg deeper) keeps every theme cohesive.
    let s_boost = if s < 0.12 { s } else { (s + 0.08).min(0.95) };
    let l1 = if is_light {
        (l + 0.08).min(0.72)
    } else {
        (l + 0.10).min(0.82)
    };
    let l3 = if is_light {
        (l - 0.07).max(0.28)
    } else {
        (l - 0.06).max(0.35)
    };

    let (r1, g1, b1) = hsl_to_rgb((h + 340.0) % 360.0, s_boost, l1);
    let (r3, g3, b3) = hsl_to_rgb((h + 20.0) % 360.0, s_boost, l3);
    (format_hex(r1, g1, b1), accent_hex.to_string(), format_hex(r3, g3, b3))
}

fn rgb_to_hsl(r: u8, g: u8, b: u8) -> (f64, f64, f64) {
    let rf = f64::from(r) / 255.0;
    let gf = f64::from(g) / 255.0;
    let bf = f64::from(b) / 255.0;
    let max = rf.max(gf).max(bf);
    let min = rf.min(gf).min(bf);
    let l = (max + min) / 2.0;
    if (max - min).abs() < f64::EPSILON {
        return (0.0, 0.0, l);
    }
    let d = max - min;
    let s = if l > 0.5 {
        d / (2.0 - max - min)
    } else {
        d / (max + min)
    };
    let mut h = if (max - rf).abs() < f64::EPSILON {
        (gf - bf) / d + if gf < bf { 6.0 } else { 0.0 }
    } else if (max - gf).abs() < f64::EPSILON {
        (bf - rf) / d + 2.0
    } else {
        (rf - gf) / d + 4.0
    };
    h *= 60.0;
    (h, s, l)
}

fn hsl_to_rgb(h: f64, s: f64, l: f64) -> (u8, u8, u8) {
    if s <= 0.0 {
        let v = (l * 255.0).round().clamp(0.0, 255.0) as u8;
        return (v, v, v);
    }
    let q = if l < 0.5 {
        l * (1.0 + s)
    } else {
        l + s - l * s
    };
    let p = 2.0 * l - q;
    let hk = (h % 360.0) / 360.0;
    let hue2rgb = |mut t: f64| {
        if t < 0.0 {
            t += 1.0;
        }
        if t > 1.0 {
            t -= 1.0;
        }
        if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        }
    };
    let r = (hue2rgb(hk + 1.0 / 3.0) * 255.0).round().clamp(0.0, 255.0) as u8;
    let g = (hue2rgb(hk) * 255.0).round().clamp(0.0, 255.0) as u8;
    let b = (hue2rgb(hk - 1.0 / 3.0) * 255.0).round().clamp(0.0, 255.0) as u8;
    (r, g, b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_dark_ristretto_theme_and_derives_gradient() {
        let raw = r##"
mode = "dark"
accent = "#f38d70"
muted = "#72696a"
background = "#2c2525"
dark_background = "#211b1b"
darker_background = "#181414"
lighter_background = "#3d2f2a"
foreground = "#e6d9db"
light_foreground = "#c3b7b8"
red = "#fd6883"
yellow = "#f9cc6c"
green = "#adda78"
magenta = "#a8a9eb"
"##;
        let t = parse_omarchy_colors_toml("ristretto", raw);
        assert_eq!(t.name, "ristretto");
        assert_eq!(t.mode, "dark");
        assert_eq!(t.bg, "#181414");
        assert_eq!(t.surface, "#2c2525");
        assert_eq!(t.o2, "#f38d70");
        assert_eq!(t.ok, "#adda78");
        assert_eq!(t.on_accent, "#141013");
        assert!(is_hex_color(&t.o1));
        assert!(is_hex_color(&t.o3));
        assert_ne!(t.o1, t.o3);
    }

    #[test]
    fn parses_light_theme_with_accessible_on_accent() {
        let raw = r##"
mode = "light"
accent = "#1e66f5"
muted = "#acb0be"
background = "#eff1f5"
dark_background = "#e3e4e8"
lighter_background = "#dce0e8"
foreground = "#4c4f69"
light_foreground = "#5c5f77"
red = "#d20f39"
yellow = "#df8e1d"
green = "#40a02b"
magenta = "#ea76cb"
"##;
        let t = parse_omarchy_colors_toml("catppuccin-latte", raw);
        assert_eq!(t.mode, "light");
        assert_eq!(t.bg, "#eff1f5");
        assert_eq!(t.surface, "#ffffff");
        assert_eq!(t.o2, "#1e66f5");
        assert_eq!(t.on_accent, "#fbf8f5");
    }
}
