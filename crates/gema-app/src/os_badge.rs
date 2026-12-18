//! Vector OS/device badge engine with 35 authentic open-source SVG brand logos + auto-detection.

use gema_core::ansi::strip_ansi_sequences;
use iced::widget::{container, svg};
use iced::{Background, Border, Color, Element, Length};

use crate::icons;
use crate::theme::{Palette, ThemeMode};

#[derive(Debug, Clone, Copy)]
pub struct OsDef {
    pub key: &'static str,
    pub svg_bytes: &'static [u8],
    pub preserve_colors: bool,
    pub light_tint: Color,
    pub dark_tint: Color,
}

const fn rgb(r: u8, g: u8, b: u8) -> Color {
    Color::from_rgb(r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0)
}

pub const OS_DEFINITIONS: &[OsDef] = &[
    OsDef {
        key: "ubuntu",
        svg_bytes: include_bytes!("../assets/os/ubuntu.svg"),
        preserve_colors: false,
        light_tint: rgb(0xE9, 0x54, 0x20),
        dark_tint: rgb(0xF9, 0x68, 0x32),
    },
    OsDef {
        key: "debian",
        svg_bytes: include_bytes!("../assets/os/debian.svg"),
        preserve_colors: true,
        light_tint: Color::WHITE,
        dark_tint: Color::WHITE,
    },
    OsDef {
        key: "mikrotik",
        svg_bytes: include_bytes!("../assets/os/mikrotik.svg"),
        preserve_colors: false,
        light_tint: rgb(0x29, 0x32, 0x39),
        dark_tint: rgb(0x38, 0xBD, 0xF8),
    },
    OsDef {
        key: "cisco",
        svg_bytes: include_bytes!("../assets/os/cisco.svg"),
        preserve_colors: false,
        light_tint: rgb(0x04, 0x9F, 0xD9),
        dark_tint: rgb(0x38, 0xBD, 0xF8),
    },
    OsDef {
        key: "centos",
        svg_bytes: include_bytes!("../assets/os/centos.svg"),
        preserve_colors: true,
        light_tint: Color::WHITE,
        dark_tint: Color::WHITE,
    },
    OsDef {
        key: "redhat",
        svg_bytes: include_bytes!("../assets/os/redhat.svg"),
        preserve_colors: true,
        light_tint: Color::WHITE,
        dark_tint: Color::WHITE,
    },
    OsDef {
        key: "fedora",
        svg_bytes: include_bytes!("../assets/os/fedora.svg"),
        preserve_colors: true,
        light_tint: Color::WHITE,
        dark_tint: Color::WHITE,
    },
    OsDef {
        key: "rocky",
        svg_bytes: include_bytes!("../assets/os/rocky.svg"),
        preserve_colors: true,
        light_tint: Color::WHITE,
        dark_tint: Color::WHITE,
    },
    OsDef {
        key: "alma",
        svg_bytes: include_bytes!("../assets/os/alma.svg"),
        preserve_colors: true,
        light_tint: Color::WHITE,
        dark_tint: Color::WHITE,
    },
    OsDef {
        key: "arch",
        svg_bytes: include_bytes!("../assets/os/arch.svg"),
        preserve_colors: true,
        light_tint: Color::WHITE,
        dark_tint: Color::WHITE,
    },
    OsDef {
        key: "alpine",
        svg_bytes: include_bytes!("../assets/os/alpine.svg"),
        preserve_colors: false,
        light_tint: rgb(0x0D, 0x59, 0x7F),
        dark_tint: rgb(0x38, 0xBD, 0xF8),
    },
    OsDef {
        key: "opensuse",
        svg_bytes: include_bytes!("../assets/os/opensuse.svg"),
        preserve_colors: true,
        light_tint: Color::WHITE,
        dark_tint: Color::WHITE,
    },
    OsDef {
        key: "freebsd",
        svg_bytes: include_bytes!("../assets/os/freebsd.svg"),
        preserve_colors: false,
        light_tint: rgb(0xAB, 0x2B, 0x28),
        dark_tint: rgb(0xEF, 0x44, 0x44),
    },
    OsDef {
        key: "openbsd",
        svg_bytes: include_bytes!("../assets/os/openbsd.svg"),
        preserve_colors: false,
        light_tint: rgb(0xCA, 0x8A, 0x04),
        dark_tint: rgb(0xF2, 0xCA, 0x30),
    },
    OsDef {
        key: "netbsd",
        svg_bytes: include_bytes!("../assets/os/netbsd.svg"),
        preserve_colors: false,
        light_tint: rgb(0xEA, 0x58, 0x0C),
        dark_tint: rgb(0xF9, 0x73, 0x16),
    },
    OsDef {
        key: "windows",
        svg_bytes: include_bytes!("../assets/os/windows.svg"),
        preserve_colors: true,
        light_tint: Color::WHITE,
        dark_tint: Color::WHITE,
    },
    OsDef {
        key: "macos",
        svg_bytes: include_bytes!("../assets/os/macos.svg"),
        preserve_colors: false,
        light_tint: rgb(0x1F, 0x29, 0x37),
        dark_tint: rgb(0xE5, 0xE7, 0xEB),
    },
    OsDef {
        key: "raspbian",
        svg_bytes: include_bytes!("../assets/os/raspbian.svg"),
        preserve_colors: true,
        light_tint: Color::WHITE,
        dark_tint: Color::WHITE,
    },
    OsDef {
        key: "juniper",
        svg_bytes: include_bytes!("../assets/os/juniper.svg"),
        preserve_colors: false,
        light_tint: rgb(0x00, 0x55, 0x96),
        dark_tint: rgb(0x38, 0xBD, 0xF8),
    },
    OsDef {
        key: "vyos",
        svg_bytes: include_bytes!("../assets/os/vyos.svg"),
        preserve_colors: false,
        light_tint: rgb(0xEA, 0x58, 0x0C),
        dark_tint: rgb(0xFF, 0x90, 0x00),
    },
    OsDef {
        key: "openwrt",
        svg_bytes: include_bytes!("../assets/os/openwrt.svg"),
        preserve_colors: false,
        light_tint: rgb(0x00, 0x95, 0xD5),
        dark_tint: rgb(0x38, 0xBD, 0xF8),
    },
    OsDef {
        key: "fortinet",
        svg_bytes: include_bytes!("../assets/os/fortinet.svg"),
        preserve_colors: false,
        light_tint: rgb(0xEE, 0x31, 0x24),
        dark_tint: rgb(0xF8, 0x71, 0x71),
    },
    OsDef {
        key: "pfsense",
        svg_bytes: include_bytes!("../assets/os/pfsense.svg"),
        preserve_colors: false,
        light_tint: rgb(0x02, 0x84, 0xC7),
        dark_tint: rgb(0x38, 0xBD, 0xF8),
    },
    OsDef {
        key: "opnsense",
        svg_bytes: include_bytes!("../assets/os/opnsense.svg"),
        preserve_colors: false,
        light_tint: rgb(0xD9, 0x4F, 0x00),
        dark_tint: rgb(0xFB, 0x92, 0x3C),
    },
    OsDef {
        key: "proxmox",
        svg_bytes: include_bytes!("../assets/os/proxmox.svg"),
        preserve_colors: false,
        light_tint: rgb(0xE5, 0x70, 0x00),
        dark_tint: rgb(0xFB, 0x92, 0x3C),
    },
    OsDef {
        key: "truenas",
        svg_bytes: include_bytes!("../assets/os/truenas.svg"),
        preserve_colors: false,
        light_tint: rgb(0x00, 0x95, 0xD5),
        dark_tint: rgb(0x38, 0xBD, 0xF8),
    },
    OsDef {
        key: "synology",
        svg_bytes: include_bytes!("../assets/os/synology.svg"),
        preserve_colors: false,
        light_tint: rgb(0x14, 0x2D, 0x53),
        dark_tint: rgb(0x60, 0xA5, 0xFA),
    },
    OsDef {
        key: "qnap",
        svg_bytes: include_bytes!("../assets/os/qnap.svg"),
        preserve_colors: false,
        light_tint: rgb(0x00, 0x73, 0xBA),
        dark_tint: rgb(0x38, 0xBD, 0xF8),
    },
    OsDef {
        key: "kali",
        svg_bytes: include_bytes!("../assets/os/kali.svg"),
        preserve_colors: true,
        light_tint: Color::WHITE,
        dark_tint: Color::WHITE,
    },
    OsDef {
        key: "nixos",
        svg_bytes: include_bytes!("../assets/os/nixos.svg"),
        preserve_colors: true,
        light_tint: Color::WHITE,
        dark_tint: Color::WHITE,
    },
    OsDef {
        key: "oracle",
        svg_bytes: include_bytes!("../assets/os/oracle.svg"),
        preserve_colors: true,
        light_tint: Color::WHITE,
        dark_tint: Color::WHITE,
    },
    OsDef {
        key: "amazon",
        svg_bytes: include_bytes!("../assets/os/amazon.svg"),
        preserve_colors: false,
        light_tint: rgb(0xD9, 0x77, 0x06),
        dark_tint: rgb(0xFF, 0x99, 0x00),
    },
    OsDef {
        key: "linux",
        svg_bytes: include_bytes!("../assets/os/linux.svg"),
        preserve_colors: true,
        light_tint: Color::WHITE,
        dark_tint: Color::WHITE,
    },
    OsDef {
        key: "network",
        svg_bytes: include_bytes!("../assets/os/network.svg"),
        preserve_colors: false,
        light_tint: rgb(0x02, 0x84, 0xC7),
        dark_tint: rgb(0x38, 0xBD, 0xF8),
    },
    OsDef {
        key: "embedded",
        svg_bytes: include_bytes!("../assets/os/embedded.svg"),
        preserve_colors: false,
        light_tint: rgb(0x47, 0x55, 0x69),
        dark_tint: rgb(0x94, 0xA3, 0xB8),
    },
];

fn lookup_os_def(key: &str) -> Option<&'static OsDef> {
    OS_DEFINITIONS.iter().find(|d| d.key == key)
}

fn resolve_alias(raw: &str) -> &str {
    match raw {
        "rhel" | "red hat" => "redhat",
        "routeros" | "rosssh" => "mikrotik",
        "darwin" | "apple" => "macos",
        "suse" => "opensuse",
        "freenas" => "truenas",
        "pve" => "proxmox",
        "dsm" => "synology",
        "qts" => "qnap",
        "fortigate" => "fortinet",
        "raspberry" | "rpi" => "raspbian",
        "amzn" | "aws" => "amazon",
        other => other,
    }
}

fn is_boundary_before(haystack: &str, idx: usize) -> bool {
    haystack[..idx]
        .chars()
        .next_back()
        .is_none_or(|c| !c.is_ascii_alphanumeric())
}

fn is_boundary_after(haystack: &str, end: usize) -> bool {
    haystack[end..]
        .chars()
        .next()
        .is_none_or(|c| !c.is_ascii_alphanumeric())
}

fn contains_word(haystack: &str, word: &str) -> bool {
    let mut start = 0;
    while let Some(pos) = haystack[start..].find(word) {
        let abs_start = start + pos;
        let abs_end = abs_start + word.len();
        if is_boundary_before(haystack, abs_start) && is_boundary_after(haystack, abs_end) {
            return true;
        }
        start = abs_start + word.len().max(1);
    }
    false
}

fn has_word_prefix_digits(haystack: &str, prefix: &str, min_digits: usize) -> bool {
    let mut start = 0;
    while let Some(pos) = haystack[start..].find(prefix) {
        let abs_start = start + pos;
        if is_boundary_before(haystack, abs_start) {
            let rest = &haystack[abs_start + prefix.len()..];
            let digit_count = rest.chars().take_while(|c| c.is_ascii_digit()).count();
            if digit_count >= min_digits {
                return true;
            }
        }
        start = abs_start + prefix.len().max(1);
    }
    false
}

fn contains_any(haystack: &str, terms: &[&str]) -> bool {
    terms.iter().any(|t| haystack.contains(t))
}

fn contains_any_word(haystack: &str, terms: &[&str]) -> bool {
    terms.iter().any(|t| contains_word(haystack, t))
}

fn detect_os_key(h: &str) -> Option<&'static str> {
    if contains_any(
        h,
        &[
            "mikrotik", "routeros", "hap-ac", "hap-ax", "hap ac", "hap ax",
        ],
    ) || has_word_prefix_digits(h, "rb", 3)
        || has_word_prefix_digits(h, "ccr", 1)
        || has_word_prefix_digits(h, "crs", 1)
    {
        return Some("mikrotik");
    }
    if h.contains("ubuntu") {
        return Some("ubuntu");
    }
    if h.contains("debian") {
        return Some("debian");
    }
    if contains_any(h, &["cisco", "catalyst", "nexus", "ios-xe", "ios-xr"]) {
        return Some("cisco");
    }
    if contains_any(h, &["juniper", "junos"])
        || contains_any_word(h, &["srx", "qfx"])
        || has_word_prefix_digits(h, "mx", 1)
    {
        return Some("juniper");
    }
    if h.contains("vyos") {
        return Some("vyos");
    }
    if h.contains("openwrt") {
        return Some("openwrt");
    }
    if contains_any(h, &["fortinet", "fortigate"]) || contains_word(h, "fgt") {
        return Some("fortinet");
    }
    if h.contains("pfsense") {
        return Some("pfsense");
    }
    if h.contains("opnsense") {
        return Some("opnsense");
    }
    if h.contains("proxmox") || contains_word(h, "pve") {
        return Some("proxmox");
    }
    if contains_any(h, &["truenas", "freenas"]) {
        return Some("truenas");
    }
    if h.contains("synology") || contains_word(h, "dsm") {
        return Some("synology");
    }
    if h.contains("qnap") || contains_word(h, "qts") {
        return Some("qnap");
    }
    if h.contains("archlinux") || contains_word(h, "arch") {
        return Some("arch");
    }
    if h.contains("alpine") {
        return Some("alpine");
    }
    if h.contains("centos") {
        return Some("centos");
    }
    if h.contains("rocky") {
        return Some("rocky");
    }
    if contains_word(h, "alma") || h.contains("almalinux") {
        return Some("alma");
    }
    if contains_any(h, &["redhat", "red hat"]) || contains_word(h, "rhel") {
        return Some("redhat");
    }
    if h.contains("fedora") {
        return Some("fedora");
    }
    if h.contains("opensuse") || contains_word(h, "suse") {
        return Some("opensuse");
    }
    if h.contains("freebsd") {
        return Some("freebsd");
    }
    if h.contains("openbsd") {
        return Some("openbsd");
    }
    if h.contains("netbsd") {
        return Some("netbsd");
    }
    if contains_any(h, &["windows", "win-server"]) || has_word_prefix_digits(h, "win", 1) {
        return Some("windows");
    }
    if contains_any(h, &["macos", "darwin", "apple"]) {
        return Some("macos");
    }
    if contains_any(h, &["raspbian", "raspberry"]) || contains_word(h, "rpi") {
        return Some("raspbian");
    }
    if h.contains("kali linux") || contains_word(h, "kali") {
        return Some("kali");
    }
    if h.contains("nixos") {
        return Some("nixos");
    }
    if h.contains("oracle") {
        return Some("oracle");
    }
    if h.contains("amazon") || contains_any_word(h, &["amzn", "aws"]) {
        return Some("amazon");
    }
    if contains_any(h, &["router", "switch", "gateway", "firewall"])
        || contains_any_word(h, &["olt", "ap"])
    {
        return Some("network");
    }
    if h.contains("linux") {
        return Some("linux");
    }
    if h.contains("dropbear") || h.contains("busybox") {
        return Some("embedded");
    }
    None
}

/// Detects an OS key from `/etc/os-release` key-value lines or `uname -s` output.
pub fn detect_os_from_os_release(output: &str) -> Option<&'static str> {
    let trimmed = output.trim();
    if trimmed.is_empty() {
        return None;
    }

    let mut id_val: Option<String> = None;
    let mut name_val: Option<String> = None;
    let mut pretty_val: Option<String> = None;
    let mut id_like_val: Option<String> = None;

    for line in trimmed.lines() {
        let line = line.trim();
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let cleaned = v
            .trim()
            .trim_matches('"')
            .trim_matches('\'')
            .to_ascii_lowercase();
        match k.trim() {
            "ID" => id_val = Some(cleaned),
            "NAME" => name_val = Some(cleaned),
            "PRETTY_NAME" => pretty_val = Some(cleaned),
            "ID_LIKE" => id_like_val = Some(cleaned),
            _ => {}
        }
    }

    if let Some(ref id) = id_val {
        let mapped = match id.as_str() {
            "ol" => "oracle",
            "amzn" => "amazon",
            "almalinux" => "alma",
            "sles" => "opensuse",
            s if s.starts_with("opensuse") => "opensuse",
            "raspbian" => "raspbian",
            "kali" => "kali",
            other => resolve_alias(other),
        };
        if let Some(def) = lookup_os_def(mapped) {
            return Some(def.key);
        }
    }

    for candidate in [pretty_val.as_deref(), name_val.as_deref()]
        .into_iter()
        .flatten()
    {
        if let Some(key) = detect_os_key(candidate) {
            return Some(key);
        }
    }

    if id_val.is_some() || id_like_val.is_some() || name_val.is_some() {
        return Some("linux");
    }

    let lower = trimmed.to_ascii_lowercase();
    if lower.contains("darwin") {
        return Some("macos");
    }
    if lower.contains("freebsd") {
        return Some("freebsd");
    }
    if lower.contains("openbsd") {
        return Some("openbsd");
    }
    if lower.contains("netbsd") {
        return Some("netbsd");
    }
    if lower.contains("mingw") || lower.contains("cygwin") || lower.contains("windows") {
        return Some("windows");
    }
    if lower.contains("linux") {
        return Some("linux");
    }

    detect_os_key(&lower)
}

/// Detects an OS/device key from initial SSH login banner or MOTD bytes (ANSI-safe).
pub fn detect_os_from_banner(raw_output: &str) -> Option<&'static str> {
    let cleaned = strip_ansi_sequences(raw_output).to_ascii_lowercase();
    if cleaned.trim().is_empty() {
        return None;
    }

    if contains_any(&cleaned, &["mikrotik", "routeros", "mmm      mmm"]) {
        return Some("mikrotik");
    }
    if cleaned.contains("proxmox virtual environment") || contains_word(&cleaned, "proxmox") {
        return Some("proxmox");
    }
    if cleaned.contains("ubuntu") {
        return Some("ubuntu");
    }
    if cleaned.contains("debian") {
        return Some("debian");
    }
    if cleaned.contains("alpine") {
        return Some("alpine");
    }
    if contains_any(&cleaned, &["red hat enterprise", "redhat"]) {
        return Some("redhat");
    }
    if cleaned.contains("rocky linux") {
        return Some("rocky");
    }
    if cleaned.contains("almalinux") {
        return Some("alma");
    }
    if cleaned.contains("centos") {
        return Some("centos");
    }
    if cleaned.contains("fedora") {
        return Some("fedora");
    }
    if cleaned.contains("arch linux") {
        return Some("arch");
    }
    if cleaned.contains("kali gnu/linux") || cleaned.contains("kali linux") {
        return Some("kali");
    }
    if contains_any(&cleaned, &["opensuse", "suse linux"]) {
        return Some("opensuse");
    }
    if cleaned.contains("oracle linux") {
        return Some("oracle");
    }
    if cleaned.contains("amazon linux") {
        return Some("amazon");
    }
    if contains_any(&cleaned, &["raspberry pi", "raspbian"]) {
        return Some("raspbian");
    }
    if cleaned.contains("nixos") {
        return Some("nixos");
    }
    if cleaned.contains("freebsd") {
        return Some("freebsd");
    }
    if cleaned.contains("openbsd") {
        return Some("openbsd");
    }
    if cleaned.contains("netbsd") {
        return Some("netbsd");
    }
    if contains_any(&cleaned, &["truenas", "freenas"]) {
        return Some("truenas");
    }
    if cleaned.contains("openwrt") {
        return Some("openwrt");
    }
    if cleaned.contains("vyos") {
        return Some("vyos");
    }
    if cleaned.contains("pfsense") {
        return Some("pfsense");
    }
    if cleaned.contains("opnsense") {
        return Some("opnsense");
    }
    if contains_any(&cleaned, &["cisco ios", "cisco nexus", "cisco nx-os"]) {
        return Some("cisco");
    }
    if contains_any(&cleaned, &["junos", "juniper networks"]) {
        return Some("juniper");
    }
    if contains_any(&cleaned, &["fortigate", "fortios"]) {
        return Some("fortinet");
    }
    if cleaned.contains("synology") {
        return Some("synology");
    }
    if cleaned.contains("qnap") {
        return Some("qnap");
    }
    None
}

/// Neutral card background & border colors for theme-consistent full-color OS logos.
pub fn neutral_badge_colors(mode: ThemeMode) -> (Color, Color) {
    match mode {
        ThemeMode::Dark => (rgb(0x26, 0x2B, 0x40), rgb(0x35, 0x3C, 0x59)),
        ThemeMode::Light => (rgb(0xF1, 0xF5, 0xF9), rgb(0xE2, 0xE8, 0xF0)),
    }
}

/// Resolves an OS definition from explicit hint first, then label/address/tags keywords.
pub fn resolve_host_os(
    os_hint: Option<&str>,
    label: &str,
    address: &str,
    tags: &[String],
) -> Option<&'static OsDef> {
    if let Some(hint) = os_hint {
        let trimmed = hint.trim().to_ascii_lowercase();
        if !trimmed.is_empty() {
            let canonical = resolve_alias(&trimmed);
            if let Some(def) =
                lookup_os_def(canonical).or_else(|| detect_os_key(&trimmed).and_then(lookup_os_def))
            {
                return Some(def);
            }
        }
    }

    let haystack = format!("{label} {address} {}", tags.join(" "))
        .trim()
        .to_ascii_lowercase();
    if haystack.is_empty() {
        return None;
    }

    detect_os_key(&haystack).and_then(lookup_os_def)
}

/// Renders an authentic full-color OS logo on a neutral rounded tile (or server fallback on `badge_navy`).
pub fn view_os_badge<'a, Message: 'a>(
    os_hint: Option<&str>,
    label: &str,
    address: &str,
    tags: &[String],
    palette: Palette,
    metrics: (f32, f32, f32),
) -> Element<'a, Message> {
    let (badge_size, icon_size, radius) = metrics;
    let resolved = resolve_host_os(os_hint, label, address, tags);
    let (bg, border_width, border_color) = match resolved {
        Some(_) => {
            let (nbg, nborder) = neutral_badge_colors(palette.mode);
            (nbg, 1.0, nborder)
        }
        None => (palette.badge_navy, 0.0, Color::TRANSPARENT),
    };
    let logo_size = (icon_size * 1.15).min((badge_size - 10.0).max(icon_size));
    let mode = palette.mode;
    let icon_el: Element<'a, Message> = match resolved {
        Some(def) => {
            let preserve = def.preserve_colors;
            let tint = if mode == ThemeMode::Dark {
                def.dark_tint
            } else {
                def.light_tint
            };
            svg(svg::Handle::from_memory(def.svg_bytes))
                .width(Length::Fixed(logo_size))
                .height(Length::Fixed(logo_size))
                .style(move |_, _| svg::Style {
                    color: if preserve { None } else { Some(tint) },
                })
                .into()
        }
        None => icons::icon(icons::SERVER, icon_size, Color::WHITE),
    };

    container(icon_el)
        .width(Length::Fixed(badge_size))
        .height(Length::Fixed(badge_size))
        .center_x(Length::Fixed(badge_size))
        .center_y(Length::Fixed(badge_size))
        .style(move |_| container::Style {
            background: Some(Background::Color(bg)),
            border: Border {
                color: border_color,
                width: border_width,
                radius: radius.into(),
            },
            ..container::Style::default()
        })
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_35_os_definitions_aliases_and_keywords() {
        assert_eq!(OS_DEFINITIONS.len(), 35);
        assert_eq!(
            resolve_host_os(Some("rhel"), "box", "1.2.3.4", &[]).map(|d| d.key),
            Some("redhat")
        );
        assert_eq!(
            resolve_host_os(Some("pve"), "box", "1.2.3.4", &[]).map(|d| d.key),
            Some("proxmox")
        );
        assert_eq!(
            resolve_host_os(None, "core-rb4011", "192.168.88.1", &[]).map(|d| d.key),
            Some("mikrotik")
        );
        assert_eq!(
            resolve_host_os(None, "edge", "10.0.0.5", &["ubuntu".into()]).map(|d| d.key),
            Some("ubuntu")
        );
        assert!(resolve_host_os(None, "web-01", "10.0.0.5", &[]).is_none());
    }

    #[test]
    fn resolves_descriptive_os_hints_and_avoids_false_positive_substrings() {
        assert_eq!(
            resolve_host_os(Some("Ubuntu 22.04 LTS"), "srv-01", "10.0.0.1", &[]).map(|d| d.key),
            Some("ubuntu")
        );
        assert_eq!(
            resolve_host_os(Some("Debian GNU/Linux 12"), "srv-02", "10.0.0.2", &[]).map(|d| d.key),
            Some("debian")
        );
        assert_eq!(
            resolve_host_os(Some("MikroTik RouterOS 7.14"), "gw-01", "10.0.0.3", &[])
                .map(|d| d.key),
            Some("mikrotik")
        );

        assert!(resolve_host_os(None, "search-node", "10.0.0.4", &[]).is_none());
        assert!(resolve_host_os(None, "archive-db", "10.0.0.5", &[]).is_none());
        assert!(resolve_host_os(None, "claws-api", "10.0.0.6", &[]).is_none());
        assert_eq!(
            resolve_host_os(None, "arch-dev", "10.0.0.7", &[]).map(|d| d.key),
            Some("arch")
        );
        assert_eq!(
            resolve_host_os(None, "core-rb4011", "192.168.88.1", &[]).map(|d| d.key),
            Some("mikrotik")
        );

        assert_eq!(OS_DEFINITIONS.len(), 35);
        for def in OS_DEFINITIONS {
            let text = std::str::from_utf8(def.svg_bytes).expect("utf8 svg").trim();
            assert!(
                text.starts_with("<svg") && text.ends_with("</svg>"),
                "invalid svg wrapper for {}",
                def.key
            );
        }
    }

    #[test]
    fn detects_os_from_os_release_and_uname_with_linux_fallback() {
        assert_eq!(
            detect_os_from_os_release("ID=ubuntu\nPRETTY_NAME=\"Ubuntu 24.04 LTS\"\n"),
            Some("ubuntu")
        );
        assert_eq!(
            detect_os_from_os_release(
                "ID=debian\nPRETTY_NAME=\"Debian GNU/Linux 12 (bookworm)\"\n"
            ),
            Some("debian")
        );
        assert_eq!(
            detect_os_from_os_release("ID=\"almalinux\"\nNAME=\"AlmaLinux\"\n"),
            Some("alma")
        );
        assert_eq!(
            detect_os_from_os_release("ID=\"ol\"\nPRETTY_NAME=\"Oracle Linux Server 9.4\"\n"),
            Some("oracle")
        );
        assert_eq!(
            detect_os_from_os_release("ID=\"amzn\"\nPRETTY_NAME=\"Amazon Linux 2023\"\n"),
            Some("amazon")
        );
        assert_eq!(
            detect_os_from_os_release(
                "ID=customdistro\nNAME=\"My Custom Distro\"\nID_LIKE=debian\n"
            ),
            Some("linux")
        );
        assert_eq!(detect_os_from_os_release("Darwin\n"), Some("macos"));
        assert_eq!(detect_os_from_os_release("FreeBSD\n"), Some("freebsd"));
        assert_eq!(detect_os_from_os_release("Linux\n"), Some("linux"));
        assert_eq!(detect_os_from_os_release(""), None);
    }

    #[test]
    fn detects_os_from_login_banner_including_mikrotik_and_ubuntu() {
        assert_eq!(
            detect_os_from_banner(
                "\x1b[1;32mWelcome to Ubuntu 20.04.6 LTS (GNU/Linux 7.0.2-6-pve x86_64)\x1b[0m\r\n"
            ),
            Some("ubuntu")
        );
        assert_eq!(
            detect_os_from_banner(
                "  MMM      MMM       KKK\r\n  MikroTik RouterOS 7.14\r\n[admin@MikroTik] > "
            ),
            Some("mikrotik")
        );
        assert_eq!(
            detect_os_from_banner("Proxmox Virtual Environment 8.2\r\n"),
            Some("proxmox")
        );
        assert_eq!(
            detect_os_from_banner("Welcome to Alpine Linux 3.20\r\n"),
            Some("alpine")
        );
        assert_eq!(
            detect_os_from_banner("Debian GNU/Linux 12\r\n"),
            Some("debian")
        );
        assert_eq!(detect_os_from_banner("random prompt $ "), None);
    }

    #[test]
    fn all_35_os_assets_are_valid_embedded_svgs_with_neutral_badge_contrast() {
        assert_eq!(OS_DEFINITIONS.len(), 35);
        for def in OS_DEFINITIONS {
            let text = std::str::from_utf8(def.svg_bytes).expect("utf8 svg").trim();
            assert!(
                text.starts_with("<svg") && text.contains("viewBox") && text.ends_with("</svg>"),
                "invalid embedded svg for {}",
                def.key
            );
            assert!(
                !text.to_ascii_lowercase().contains("<script"),
                "unsafe script in {}",
                def.key
            );
        }
        let (dark_bg, dark_border) = neutral_badge_colors(crate::theme::ThemeMode::Dark);
        let (light_bg, light_border) = neutral_badge_colors(crate::theme::ThemeMode::Light);
        assert_ne!(dark_bg, dark_border);
        assert_ne!(light_bg, light_border);
        assert_ne!(dark_bg, Color::BLACK);
        assert_ne!(light_bg, Color::WHITE);
    }
}
