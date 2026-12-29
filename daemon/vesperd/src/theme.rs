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
    passwd.lines().find_map(|line| {
        let parts: Vec<&str> = line.split(':').collect();
        let dir = parts.get(5)?.trim();
        (parts[0] == username && !dir.is_empty()).then(|| PathBuf::from(dir))
    })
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

    let get_opt = |keys: &[&str]| keys.iter().find_map(|&k| normalize_hex_color(map.get(k)?));
    let get_any = |keys: &[&str], fallback: &str| get_opt(keys).unwrap_or_else(|| fallback.to_string());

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

    // Text sits on the page, cards and tiles, and pills and key hints tint those a little toward `fg`.
    let under_text = [&bg, &surface, &panel].map(|c| mix_hex(c, &fg, 0.05));
    // Tiles turn `panel2` under the mouse. Their labels are grey and their numbers can be in the accent.
    let under_tile_text = [&under_text[..], std::slice::from_ref(&panel2)].concat();

    let quieter = |keys: &[&str], missing: f64, same_as_text: f64, min_contrast: f64| {
        let seed = match get_opt(keys) {
            None => mix_hex(&fg, &surface, missing),
            Some(color) if color == fg => mix_hex(&fg, &surface, same_as_text),
            Some(color) => color,
        };
        ensure_readable_tone(&seed, &under_tile_text, &fg, min_contrast)
    };
    let mute = quieter(&["light_foreground", "light_fg", "muted", "color8"], 0.30, 0.28, 4.5);
    let dim = quieter(&["muted", "color8", "dark_foreground", "dark_fg"], 0.45, 0.42, 3.0);

    let accent = get_any(&["accent", "color4"], "#ff5a1f");
    let (o1, o2, o3) = derive_gradient_stops(&accent, is_light);
    let [o1, o2, o3] = [o1, o2, o3].map(|stop| ensure_readable_color(stop, &under_tile_text, &fg, 3.0));
    let (dark, light) = ("#141013", "#fbf8f5");
    let (on_accent, opposite) = if contrast_ratio(&o2, dark) >= contrast_ratio(&o2, light) { (dark, light) } else { (light, dark) };
    let on_accent = on_accent.to_string();
    // Buttons run from `o1` to `o3`, and their labels reach the far end.
    let o3 = ensure_readable_color(o3, std::slice::from_ref(&on_accent), opposite, 4.5);

    let readable = |color: String| ensure_readable_color(color, &under_text, &fg, 4.5);
    let ok = readable(get_any(&["green", "color2"], if is_light { "#2d8a4e" } else { "#3ee07a" }));
    let warn = readable(get_any(&["yellow", "color3"], if is_light { "#c87d14" } else { "#ffb020" }));
    let danger = readable(get_any(&["red", "color1"], if is_light { "#d20f39" } else { "#ff4b5c" }));
    let plan = readable(get_any(&["magenta", "color5"], "#8a7dff"));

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
    let short = s.strip_prefix('#').filter(|digits| digits.len() == 3 && digits.is_ascii());
    let long = short.map_or_else(|| s.to_string(), |digits| format!("#{}", digits.chars().flat_map(|c| [c, c]).collect::<String>()));
    is_hex_color(&long).then(|| long.to_ascii_lowercase())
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

fn min_contrast_on(color: &str, backgrounds: &[String]) -> f64 {
    backgrounds.iter().map(|b| contrast_ratio(color, b)).fold(f64::INFINITY, f64::min)
}

/// Blends `candidate` toward `fg` only when needed so that text in it stays readable
/// against each of the `backgrounds` on any theme.
fn ensure_readable_tone(candidate: &str, backgrounds: &[String], fg: &str, min_contrast: f64) -> String {
    if min_contrast_on(candidate, backgrounds) >= min_contrast {
        return candidate.to_string();
    }
    if min_contrast_on(fg, backgrounds) < min_contrast {
        return fg.to_string();
    }
    let mut lo = 0.0_f64;
    let mut hi = 1.0_f64;
    let mut best = fg.to_string();
    for _ in 0..12 {
        let mid = (lo + hi) * 0.5;
        let probe = mix_hex(candidate, fg, mid);
        if min_contrast_on(&probe, backgrounds) >= min_contrast {
            best = probe;
            hi = mid;
        } else {
            lo = mid;
        }
    }
    best
}

/// As `ensure_readable_tone`, but changes only the lightness, so that a warning keeps its hue.
fn ensure_readable_color(color: String, backgrounds: &[String], fg: &str, min_contrast: f64) -> String {
    let (r, g, b) = parse_rgb(&color);
    let (h, s, l) = rgb_to_hsl(r, g, b);
    let end = if relative_luminance(fg) < relative_luminance(&backgrounds[0]) { 0.0 } else { 1.0 };
    let lighter_or_darker = (1..=40).map(|step| {
        let (r, g, b) = hsl_to_rgb(h, s, l + (end - l) * f64::from(step) / 40.0);
        format_hex(r, g, b)
    });
    std::iter::once(color).chain(lighter_or_darker).find(|c| min_contrast_on(c, backgrounds) >= min_contrast).unwrap_or_else(|| fg.to_string())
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
    let [rf, gf, bf] = [r, g, b].map(|c| f64::from(c) / 255.0);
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
    let channel = |mut t: f64| {
        if t < 0.0 {
            t += 1.0;
        }
        if t > 1.0 {
            t -= 1.0;
        }
        let value = if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        };
        (value * 255.0).round().clamp(0.0, 255.0) as u8
    };
    (channel(hk + 1.0 / 3.0), channel(hk), channel(hk - 1.0 / 3.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The lowest contrast `color` has where the console puts text: on the page, a card or a tile, and on a pill there.
    fn faintest(t: &OmarchyTheme, color: &str) -> f64 {
        let places = [&t.bg, &t.surface, &t.panel];
        places.iter().flat_map(|p| [(*p).clone(), mix_hex(p, &t.fg, 0.05)]).map(|p| contrast_ratio(color, &p)).fold(f64::INFINITY, f64::min)
    }

    /// Not a test: tests/themes/run.sh gives the parent page the colors that vesperd makes of each theme.
    #[test]
    #[ignore = "needs VESPER_THEMES"]
    fn writes_the_parent_pages_colors() {
        let dir = PathBuf::from(std::env::var("VESPER_THEMES").unwrap());
        let themes: std::collections::BTreeMap<String, std::collections::BTreeMap<String, String>> =
            serde_json::from_str(&fs::read_to_string(dir.join("themes.json")).unwrap()).unwrap();
        let page: Vec<_> = themes.iter().map(|(name, colors)| {
            let raw: String = colors.iter().map(|(key, value)| format!("{key} = \"{value}\"\n")).collect();
            parse_omarchy_colors_toml(name, &raw)
        }).collect();
        fs::write(dir.join("page.json"), serde_json::to_string(&page).unwrap()).unwrap();
    }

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
        for (color, least) in [(&t.mute, 4.5), (&t.warn, 4.5), (&t.dim, 3.0)] {
            assert!(faintest(&t, color) >= least, "{color}");
        }
        let hue = |color: &str| { let (r, g, b) = parse_rgb(color); rgb_to_hsl(r, g, b).0 };
        assert!((hue(&t.warn) - hue("#df8e1d")).abs() < 3.0, "the warning stays yellow: {}", t.warn);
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
                "miasma",
                r##"
mode = "dark"
accent = "#78824b"
background = "#222222"
foreground = "#c2c2b0"
red = "#685742"
yellow = "#b36d43"
green = "#5f875f"
magenta = "#bb7744"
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
            for (what, color, least) in [
                ("fg", &t.fg, 4.5), ("mute", &t.mute, 4.5), ("dim", &t.dim, 3.0), ("o1", &t.o1, 3.0), ("o2", &t.o2, 3.0), ("o3", &t.o3, 3.0),
                ("ok", &t.ok, 4.5), ("warn", &t.warn, 4.5), ("danger", &t.danger, 4.5), ("plan", &t.plan, 4.5),
            ] {
                assert!(faintest(&t, color) >= least, "{name}: {what} {color} is too faint, {:.2}", faintest(&t, color));
            }
            for color in [&t.dim, &t.o1, &t.o2, &t.o3] {
                assert!(contrast_ratio(color, &t.panel2) >= 3.0, "{name}: {color} is too faint on a tile under the mouse");
            }
            for color in [&t.o2, &t.o3] {
                assert!(contrast_ratio(color, &t.on_accent) >= 4.5, "{name}: {} is too faint on {color}", t.on_accent);
            }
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
color1 = "#8f2f26" # danger
color2 = "#4a5a10"
color3 = "#6b5000"
color5 = "#8a2f5f"
color8 = "#878580"
"##;
        let t = parse_omarchy_colors_toml_with_hint("legacy-light", raw, true);
        assert_eq!(t.mode, "light");
        assert_eq!(t.bg, "#fffcf0");
        assert_eq!(t.fg, "#100f0f");
        assert_eq!(t.o2, "#205ea6");
        assert_eq!(t.danger, "#8f2f26");
        assert_eq!(t.ok, "#4a5a10");
        assert_eq!(t.warn, "#6b5000");
        assert_eq!(t.plan, "#8a2f5f");
    }
}
