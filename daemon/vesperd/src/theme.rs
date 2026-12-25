use vesper_common::protocol::OmarchyTheme;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::apps::read_bounded_utf8;

/// Resolves the active Omarchy theme for the household owner (or active desktop user).
pub fn load_active_omarchy_theme(owner_username: Option<&str>) -> OmarchyTheme {
    if let Some(base) = find_omarchy_state_dir(owner_username)
        && let Some(theme) = load_theme_from_dir(&base)
    {
        return theme;
    }
    OmarchyTheme::spritehawk_default()
}

/// Finds `<home>/.local/state/omarchy/current` (or legacy `<home>/.config/omarchy/current`)
/// for the owner or the most recently updated home dir.
fn find_omarchy_state_dir(owner_username: Option<&str>) -> Option<PathBuf> {
    if let Some(user) = owner_username
        && let Some(home) = home_dir_for_user(user)
        && let Some(p) = find_omarchy_dir_in_home(&home)
    {
        return Some(p);
    }

    // Fallback: scan /home/* for an Omarchy theme state dir, preferring most recently modified colors.toml.
    let mut best: Option<(std::time::SystemTime, PathBuf)> = None;
    if let Ok(entries) = fs::read_dir("/home") {
        for entry in entries.flatten() {
            if let Some(cur) = find_omarchy_dir_in_home(&entry.path()) {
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
    }
    best.map(|(_, p)| p)
}

fn find_omarchy_dir_in_home(home: &Path) -> Option<PathBuf> {
    for rel in [".local/state/omarchy/current", ".config/omarchy/current"] {
        let p = home.join(rel);
        if p.join("theme/colors.toml").is_file() {
            return Some(p);
        }
    }
    None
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
    let theme_dir = current_dir.join("theme");
    let raw = read_bounded_utf8(&theme_dir.join("colors.toml"))?;
    let name = read_bounded_utf8(&current_dir.join("theme.name"))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "omarchy".to_string());
    let has_light_marker = theme_dir.join("light.mode").exists();
    Some(parse_omarchy_colors_toml_with_hint(&name, &raw, has_light_marker))
}

/// Parses an Omarchy `colors.toml` into an `OmarchyTheme` preserving the 3-stop gradient style.
#[cfg(test)]
pub fn parse_omarchy_colors_toml(name: &str, raw: &str) -> OmarchyTheme {
    parse_omarchy_colors_toml_with_hint(name, raw, false)
}

fn parse_omarchy_colors_toml_with_hint(name: &str, raw: &str, has_light_marker: bool) -> OmarchyTheme {
    let mut map: HashMap<String, String> = HashMap::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = trimmed.split_once('=') {
            let key = k.trim().to_ascii_lowercase();
            let val = parse_toml_scalar(v);
            if !key.is_empty() && !val.is_empty() {
                map.insert(key, val);
            }
        }
    }

    let get_any = |keys: &[&str], fallback: &str| -> String {
        for &k in keys {
            if let Some(v) = map.get(k)
                && let Some(hex) = normalize_hex_color(v)
            {
                return hex;
            }
        }
        fallback.to_string()
    };

    let get_opt = |keys: &[&str]| -> Option<String> {
        for &k in keys {
            if let Some(v) = map.get(k)
                && let Some(hex) = normalize_hex_color(v)
            {
                return Some(hex);
            }
        }
        None
    };

    let mode = map
        .get("mode")
        .map(|m| m.to_ascii_lowercase())
        .filter(|m| m == "light" || m == "dark")
        .unwrap_or_else(|| {
            if has_light_marker {
                return "light".to_string();
            }
            let bg_guess = get_any(&["background", "bg", "color0"], "#09080a");
            if relative_luminance(&bg_guess) > 0.45 {
                "light".to_string()
            } else {
                "dark".to_string()
            }
        });

    let is_light = mode == "light";
    let base_bg = get_any(
        &["background", "bg", "color0"],
        if is_light { "#eff1f5" } else { "#181519" },
    );
    let fg = get_any(
        &["foreground", "fg", "color7"],
        if is_light { "#1f2330" } else { "#f5f0ea" },
    );

    let (bg, panel, surface, panel2) = if is_light {
        let surface_color = "#ffffff".to_string();
        // Pure-white light themes (like Omarchy's `white`) share `#ffffff` for background;
        // step the page canvas down to `dark_background` so elevated cards stay distinct.
        let canvas_bg = if base_bg.eq_ignore_ascii_case("#ffffff") {
            get_opt(&["dark_background", "dark_bg"])
                .unwrap_or_else(|| mix_hex(&base_bg, &fg, 0.04))
        } else {
            base_bg.clone()
        };
        let panel_color = get_opt(&["dark_background", "dark_bg"])
            .unwrap_or_else(|| mix_hex(&canvas_bg, &fg, 0.05));
        let panel2_color = get_opt(&["lighter_background", "lighter_bg"])
            .unwrap_or_else(|| mix_hex(&canvas_bg, &fg, 0.08));
        (canvas_bg, panel_color, surface_color, panel2_color)
    } else {
        let canvas_bg = get_opt(&["darker_background", "darker_bg", "dark_background", "dark_bg", "background", "bg", "color0"])
            .unwrap_or_else(|| "#09080a".to_string());
        let panel_color = get_opt(&["dark_background", "dark_bg", "background", "bg", "color0"])
            .unwrap_or_else(|| "#131113".to_string());
        let panel2_color = get_opt(&["lighter_background", "lighter_bg"])
            .unwrap_or_else(|| mix_hex(&base_bg, &fg, 0.08));
        // On ultra-dark themes like `vantablack`, `background` (#000000) can be darker than
        // `darker_background` (#070707); lift `surface` above `canvas_bg` so cards separate cleanly.
        let surface_color = if relative_luminance(&base_bg) + 0.002 < relative_luminance(&canvas_bg) {
            if relative_luminance(&panel_color) > relative_luminance(&canvas_bg) {
                panel_color.clone()
            } else {
                mix_hex(&canvas_bg, &fg, 0.07)
            }
        } else {
            base_bg.clone()
        };
        (canvas_bg, panel_color, surface_color, panel2_color)
    };

    let raw_mute = get_opt(&["light_foreground", "light_fg", "muted", "color8"])
        .unwrap_or_else(|| mix_hex(&fg, &surface, 0.30));
    let mute_seed = if raw_mute.eq_ignore_ascii_case(&fg) {
        mix_hex(&fg, &surface, 0.28)
    } else {
        raw_mute
    };
    let mute = ensure_readable_tone(&mute_seed, &bg, &surface, &fg, 4.5);

    let raw_dim = get_opt(&["muted", "color8", "dark_foreground", "dark_fg"])
        .unwrap_or_else(|| mix_hex(&fg, &surface, 0.45));
    let dim_seed = if raw_dim.eq_ignore_ascii_case(&fg) {
        mix_hex(&fg, &surface, 0.42)
    } else {
        raw_dim
    };
    let dim = ensure_readable_tone(&dim_seed, &bg, &surface, &fg, 3.0);

    let accent = get_any(&["accent", "color4"], "#ff5a1f");
    let (o1, o2, o3) = derive_gradient_stops(&accent, is_light);
    let on_accent = if contrast_ratio(&o2, "#141013") >= contrast_ratio(&o2, "#fbf8f5") {
        "#141013".to_string()
    } else {
        "#fbf8f5".to_string()
    };

    let ok = get_any(&["green", "color2"], if is_light { "#2d8a4e" } else { "#3ee07a" });
    let warn = get_any(&["yellow", "color3"], if is_light { "#c87d14" } else { "#ffb020" });
    let danger = get_any(&["red", "color1"], if is_light { "#d20f39" } else { "#ff4b5c" });
    let plan = get_any(&["magenta", "color5"], "#8a7dff");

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

fn parse_toml_scalar(raw: &str) -> String {
    let s = raw.trim();
    if let Some(quote) = s.chars().next().filter(|&c| c == '"' || c == '\'') {
        let rest = &s[quote.len_utf8()..];
        if let Some(end) = rest.find(quote) {
            return rest[..end].trim().to_string();
        }
        return rest.trim().to_string();
    }
    // Unquoted scalar: strip trailing `# comment` unless `#` starts a hex color at byte 0.
    let stripped = if let Some(after_hash) = s.strip_prefix('#') {
        let hex_end = after_hash
            .find(|c: char| !c.is_ascii_hexdigit())
            .map(|i| i + 1)
            .unwrap_or(s.len());
        &s[..hex_end]
    } else {
        s.split('#').next().unwrap_or(s)
    };
    stripped.trim().to_string()
}

fn normalize_hex_color(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    if bytes.first().copied() != Some(b'#') {
        return None;
    }
    if bytes.len() == 7 && bytes[1..].iter().all(|b| b.is_ascii_hexdigit()) {
        return Some(s.to_ascii_lowercase());
    }
    if bytes.len() == 4 && bytes[1..].iter().all(|b| b.is_ascii_hexdigit()) {
        let r = s.as_bytes()[1] as char;
        let g = s.as_bytes()[2] as char;
        let b = s.as_bytes()[3] as char;
        return Some(format!("#{r}{r}{g}{g}{b}{b}").to_ascii_lowercase());
    }
    None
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

fn mix_hex(a: &str, b: &str, t: f64) -> String {
    let t = t.clamp(0.0, 1.0);
    let (ar, ag, ab) = parse_rgb(a);
    let (br, bg, bb) = parse_rgb(b);
    let blend = |x: u8, y: u8| -> u8 {
        (f64::from(x) + (f64::from(y) - f64::from(x)) * t)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    format_hex(blend(ar, br), blend(ag, bg), blend(ab, bb))
}

fn contrast_ratio(a: &str, b: &str) -> f64 {
    let la = relative_luminance(a);
    let lb = relative_luminance(b);
    let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

fn min_surface_contrast(color: &str, bg: &str, surface: &str) -> f64 {
    contrast_ratio(color, bg).min(contrast_ratio(color, surface))
}

/// Blends `candidate` toward `fg` only when needed so muted/dim text remains readable
/// against both the canvas (`bg`) and elevated cards (`surface`) on any theme.
fn ensure_readable_tone(candidate: &str, bg: &str, surface: &str, fg: &str, min_contrast: f64) -> String {
    if min_surface_contrast(candidate, bg, surface) >= min_contrast {
        return candidate.to_string();
    }
    if min_surface_contrast(fg, bg, surface) < min_contrast {
        return fg.to_string();
    }
    let mut lo = 0.0_f64;
    let mut hi = 1.0_f64;
    let mut best = fg.to_string();
    for _ in 0..12 {
        let mid = (lo + hi) * 0.5;
        let probe = mix_hex(candidate, fg, mid);
        if min_surface_contrast(&probe, bg, surface) >= min_contrast {
            best = probe;
            hi = mid;
        } else {
            lo = mid;
        }
    }
    best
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
    fn a_named_pipe_as_theme_name_does_not_stall_vesperd() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("theme")).unwrap();
        fs::write(dir.path().join("theme/colors.toml"), "background = \"#101010\"\n").unwrap();
        assert!(std::process::Command::new("mkfifo").arg(dir.path().join("theme.name")).status().unwrap().success());
        let (tx, rx) = std::sync::mpsc::channel();
        let path = dir.path().to_path_buf();
        std::thread::spawn(move || tx.send(load_theme_from_dir(&path).map(|t| t.name)));
        let theme = rx.recv_timeout(std::time::Duration::from_secs(5)).expect("must not wait on the pipe");
        assert_eq!(theme.as_deref(), Some("omarchy"));
    }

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
        assert!(min_surface_contrast(&t.mute, &t.bg, &t.surface) >= 4.5);
        assert!(min_surface_contrast(&t.dim, &t.bg, &t.surface) >= 3.0);
    }

    #[test]
    fn maintains_readable_contrast_across_tricky_omarchy_themes() {
        let cases = [
            (
                "everforest",
                r##"
mode = "dark"
accent = "#7fbbb3"
muted = "#475258"
background = "#2d353b"
dark_background = "#21272c"
darker_background = "#181d20"
lighter_background = "#343f44"
foreground = "#d3c6aa"
light_foreground = "#9da9a0"
red = "#e67e80"
yellow = "#dbbc7f"
green = "#a7c080"
magenta = "#d699b6"
"##,
                "dark",
                "#141013",
            ),
            (
                "nord",
                r##"
mode = "dark"
accent = "#81a1c1"
muted = "#4c566a"
background = "#2e3440"
dark_background = "#222730"
darker_background = "#191c23"
lighter_background = "#3b4252"
foreground = "#d8dee9"
light_foreground = "#adb5c4"
"##,
                "dark",
                "#141013",
            ),
            (
                "vantablack",
                r##"
mode = "dark"
accent = "#8d8d8d"
muted = "#7a7a7a"
background = "#000000"
dark_background = "#090909"
darker_background = "#070707"
lighter_background = "#1a1a1a"
foreground = "#ffffff"
light_foreground = "#ececec"
"##,
                "dark",
                "#141013",
            ),
            (
                "matte-black",
                r##"
mode = "dark"
accent = "#e68e0d"
muted = "#333333"
background = "#121212"
dark_background = "#0d0d0d"
darker_background = "#090909"
lighter_background = "#1e1e1e"
foreground = "#bebebe"
light_foreground = "#8a8a8d"
"##,
                "dark",
                "#141013",
            ),
            (
                "rose-pine",
                r##"
mode = "light"
accent = "#56949f"
muted = "#cecacd"
background = "#faf4ed"
dark_background = "#ede7e1"
lighter_background = "#f2e9e1"
foreground = "#575279"
light_foreground = "#6e6a86"
"##,
                "light",
                "#141013",
            ),
            (
                "white",
                r##"
mode = "light"
accent = "#6e6e6e"
muted = "#808080"
background = "#ffffff"
dark_background = "#f5f5f5"
lighter_background = "#c0c0c0"
foreground = "#000000"
light_foreground = "#000000"
"##,
                "light",
                "#fbf8f5",
            ),
            (
                "flexoki-light",
                r##"
mode = "light"
accent = "#205EA6"
muted = "#B7B5AC"
background = "#FFFCF0"
dark_background = "#f2efe4"
lighter_background = "#E6E4D9"
foreground = "#100F0F"
light_foreground = "#403E3C"
"##,
                "light",
                "#fbf8f5",
            ),
        ];

        for (name, raw, expected_mode, expected_on_accent) in cases {
            let t = parse_omarchy_colors_toml(name, raw);
            assert_eq!(t.mode, expected_mode, "{name} mode");
            assert_eq!(t.on_accent, expected_on_accent, "{name} on_accent");
            assert!(
                min_surface_contrast(&t.fg, &t.bg, &t.surface) >= 4.5,
                "{name} fg contrast too low: fg={} bg={} surface={}",
                t.fg,
                t.bg,
                t.surface
            );
            assert!(
                min_surface_contrast(&t.mute, &t.bg, &t.surface) >= 4.5,
                "{name} mute contrast too low: mute={} bg={} surface={}",
                t.mute,
                t.bg,
                t.surface
            );
            assert!(
                min_surface_contrast(&t.dim, &t.bg, &t.surface) >= 3.0,
                "{name} dim contrast too low: dim={} bg={} surface={}",
                t.dim,
                t.bg,
                t.surface
            );
            assert!(
                contrast_ratio(&t.o2, &t.on_accent) >= 4.5,
                "{name} on_accent contrast too low: o2={} on_accent={}",
                t.o2,
                t.on_accent
            );
            if name == "white" {
                assert_ne!(t.bg, t.surface, "white theme must separate canvas from cards");
                assert_ne!(t.mute, t.fg, "white theme mute should step down from pure fg");
            }
            if name == "vantablack" {
                assert!(
                    relative_luminance(&t.surface) >= relative_luminance(&t.bg),
                    "vantablack cards should not be darker than canvas"
                );
            }
        }
    }

    #[test]
    fn parses_inline_comments_legacy_aliases_and_light_marker() {
        let raw = r##"
bg = "#fffcf0" # warm paper
fg = "#100f0f" # charcoal ink
color4 = "#205ea6" # accent fallback
color1 = "#d14d41" # danger
color2 = "#879a39"
color3 = "#d0a215"
color5 = "#ce5d97"
color8 = "#878580"
"##;
        let t = parse_omarchy_colors_toml_with_hint("legacy-light", raw, true);
        assert_eq!(t.mode, "light");
        assert_eq!(t.bg, "#fffcf0");
        assert_eq!(t.fg, "#100f0f");
        assert_eq!(t.o2, "#205ea6");
        assert_eq!(t.danger, "#d14d41");
        assert_eq!(t.ok, "#879a39");
        assert_eq!(t.warn, "#d0a215");
        assert_eq!(t.plan, "#ce5d97");
    }
}
