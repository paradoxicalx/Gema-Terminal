//! Vector OS/device badge engine mirroring Lintas's 35 OS definitions + server fallback.

use iced::widget::{container, svg};
use iced::{Background, Border, Color, Element, Length};

use crate::icons;
use crate::theme::Palette;

#[derive(Debug, Clone, Copy)]
pub struct OsDef {
    pub key: &'static str,
    pub bg: Color,
    pub svg_bytes: &'static [u8],
    pub preserve_colors: bool,
}

const fn rgb(r: u8, g: u8, b: u8) -> Color {
    Color::from_rgb(r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0)
}

pub const OS_DEFINITIONS: &[OsDef] = &[
    OsDef {
        key: "ubuntu",
        bg: rgb(0xE9, 0x54, 0x20),
        preserve_colors: false,
        svg_bytes: br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"><circle cx="12" cy="12" r="4.6"/><circle cx="12" cy="4.2" r="1.6" fill="currentColor" stroke="none"/><circle cx="5.2" cy="16" r="1.6" fill="currentColor" stroke="none"/><circle cx="18.8" cy="16" r="1.6" fill="currentColor" stroke="none"/></svg>"#,
    },
    OsDef {
        key: "debian",
        bg: rgb(0xD7, 0x0A, 0x53),
        preserve_colors: false,
        svg_bytes: br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.1" stroke-linecap="round"><path d="M12 4a8 8 0 1 1-7.5 10.6A6 6 0 1 1 15 9a3.5 3.5 0 1 1-4.8 3.2"/></svg>"#,
    },
    OsDef {
        key: "mikrotik",
        bg: rgb(0x00, 0x37, 0x56),
        preserve_colors: false,
        svg_bytes: br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.3" stroke-linecap="round" stroke-linejoin="round"><polyline points="4 8 8 12 12 8 16 12 20 8"/><polyline points="4 13 8 17 12 13 16 17 20 13"/></svg>"#,
    },
    OsDef {
        key: "cisco",
        bg: rgb(0x04, 0x9F, 0xD9),
        preserve_colors: false,
        svg_bytes: br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="currentColor"><rect x="3" y="11" width="1.6" height="6" rx="0.8"/><rect x="6" y="7" width="1.6" height="10" rx="0.8"/><rect x="9" y="5" width="1.6" height="12" rx="0.8"/><rect x="12" y="4" width="1.6" height="13" rx="0.8"/><rect x="15" y="5" width="1.6" height="12" rx="0.8"/><rect x="18" y="7" width="1.6" height="10" rx="0.8"/><rect x="20.5" y="11" width="1.6" height="6" rx="0.8"/></svg>"#,
    },
    OsDef {
        key: "centos",
        bg: rgb(0x26, 0x25, 0x77),
        preserve_colors: true,
        svg_bytes: br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><polygon points="12,3 14.8,8.2 9.2,8.2" fill="#FFA500"/><polygon points="12,21 9.2,15.8 14.8,15.8" fill="#20B2AA"/><polygon points="3,12 8.2,9.2 8.2,14.8" fill="#729FCF"/><polygon points="21,12 15.8,14.8 15.8,9.2" fill="#93227F"/><circle cx="12" cy="12" r="2.1" fill="#FFFFFF"/></svg>"##,
    },
    OsDef {
        key: "redhat",
        bg: rgb(0xEE, 0x00, 0x00),
        preserve_colors: false,
        svg_bytes: br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M5 15c2-4 5-7 7-7s5 3 7 7"/><ellipse cx="12" cy="16.5" rx="9" ry="2.5"/></svg>"#,
    },
    OsDef {
        key: "fedora",
        bg: rgb(0x29, 0x41, 0x72),
        preserve_colors: false,
        svg_bytes: br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><circle cx="12" cy="12" r="8"/><path d="M12 16v-5a2.5 2.5 0 0 1 5 0"/><line x1="9" y1="12" x2="15" y2="12"/></svg>"#,
    },
    OsDef {
        key: "rocky",
        bg: rgb(0x10, 0xB9, 0x81),
        preserve_colors: false,
        svg_bytes: br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linejoin="round"><polygon points="12 3 20 19 4 19"/><polyline points="8 19 12 12 16 19"/></svg>"#,
    },
    OsDef {
        key: "alma",
        bg: rgb(0x02, 0x84, 0xC7),
        preserve_colors: false,
        svg_bytes: br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="currentColor"><circle cx="8" cy="8" r="3"/><circle cx="16" cy="8" r="3"/><circle cx="8" cy="16" r="3"/><circle cx="16" cy="16" r="3"/></svg>"#,
    },
    OsDef {
        key: "arch",
        bg: rgb(0x17, 0x93, 0xD1),
        preserve_colors: false,
        svg_bytes: br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linejoin="round"><polygon points="12 3 4 20 12 16 20 20"/></svg>"#,
    },
    OsDef {
        key: "alpine",
        bg: rgb(0x0D, 0x59, 0x7F),
        preserve_colors: false,
        svg_bytes: br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linejoin="round"><polygon points="3 18 10 6 15 15"/><polygon points="12 18 17 10 21 18"/></svg>"#,
    },
    OsDef {
        key: "opensuse",
        bg: rgb(0x73, 0xBA, 0x25),
        preserve_colors: false,
        svg_bytes: br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><path d="M4 14c0 3.2 3 5.5 8 5.5s8-2.3 8-5.5-3-6.5-8-6.5c-2.2 0-4 .6-5.2 1.6L4 14z"/><circle cx="9.5" cy="12" r="1.4" fill="currentColor"/></svg>"#,
    },
    OsDef {
        key: "freebsd",
        bg: rgb(0xAB, 0x2B, 0x28),
        preserve_colors: false,
        svg_bytes: br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><circle cx="12" cy="13.5" r="6"/><path d="M7 9 5 4l4.5 2.5"/><path d="M17 9 19 4l-4.5 2.5"/></svg>"#,
    },
    OsDef {
        key: "openbsd",
        bg: rgb(0xF2, 0xCA, 0x30),
        preserve_colors: true,
        svg_bytes: br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#1E222D" stroke-width="2" stroke-linecap="round"><ellipse cx="12" cy="12" rx="6.5" ry="4.8"/><circle cx="9.2" cy="11.5" r="1" fill="#1E222D"/><path d="M5 12 2.5 9.5m0 5L5 12m14 0 2.5-2.5m0 5L19 12"/></svg>"##,
    },
    OsDef {
        key: "netbsd",
        bg: rgb(0xF2, 0x67, 0x11),
        preserve_colors: false,
        svg_bytes: br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"><line x1="5" y1="4" x2="5" y2="20"/><polygon points="5 5 19 9 5 13"/></svg>"#,
    },
    OsDef {
        key: "windows",
        bg: rgb(0x00, 0x78, 0xD4),
        preserve_colors: false,
        svg_bytes: br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="currentColor"><rect x="3" y="4" width="8" height="7" rx="1"/><rect x="13" y="3" width="8" height="8" rx="1"/><rect x="3" y="13" width="8" height="7" rx="1"/><rect x="13" y="13" width="8" height="8" rx="1"/></svg>"#,
    },
    OsDef {
        key: "macos",
        bg: rgb(0x37, 0x41, 0x51),
        preserve_colors: false,
        svg_bytes: br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><path d="M12 6c3.5 0 6 2.6 6 6.8 0 3.7-2 6.7-4.4 6.7-.9 0-1.2-.4-1.6-.4s-.7.4-1.6.4C8 19.5 6 16.5 6 12.8 6 8.6 8.5 6 12 6z"/><path d="M12 6c.4-1.8 1.5-2.8 3-3"/></svg>"#,
    },
    OsDef {
        key: "raspbian",
        bg: rgb(0xC5, 0x1A, 0x4A),
        preserve_colors: true,
        svg_bytes: br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M12 8c-2-2-4-1.5-4.5-1 0 1.8 1 3 3 3.5" fill="#48BB78"/><path d="M12 8c2-2 4-1.5 4.5-1 0 1.8-1 3-3 3.5" fill="#48BB78"/><circle cx="12" cy="14.5" r="5" fill="#FFFFFF"/></svg>"##,
    },
    OsDef {
        key: "juniper",
        bg: rgb(0x00, 0x55, 0x96),
        preserve_colors: false,
        svg_bytes: br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linejoin="round"><polygon points="12 3 18 7.5 18 16.5 12 21 6 16.5 6 7.5"/><polygon points="12 7 15 9.5 15 14.5 12 17 9 14.5 9 9.5"/></svg>"#,
    },
    OsDef {
        key: "vyos",
        bg: rgb(0x00, 0x59, 0x9C),
        preserve_colors: false,
        svg_bytes: br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.1" stroke-linecap="round"><circle cx="12" cy="12" r="8"/><polyline points="8 9 12 15 16 9"/></svg>"#,
    },
    OsDef {
        key: "openwrt",
        bg: rgb(0x00, 0xA2, 0xE8),
        preserve_colors: false,
        svg_bytes: br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><rect x="3" y="13" width="18" height="7" rx="2"/><path d="M8.5 9.5a5 5 0 0 1 7 0"/><path d="M6 6.5a8.5 8.5 0 0 1 12 0"/></svg>"#,
    },
    OsDef {
        key: "fortinet",
        bg: rgb(0xEE, 0x31, 0x24),
        preserve_colors: false,
        svg_bytes: br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="currentColor"><rect x="4" y="4" width="6.5" height="6.5" rx="1.2"/><rect x="13.5" y="4" width="6.5" height="6.5" rx="1.2"/><rect x="4" y="13.5" width="6.5" height="6.5" rx="1.2"/><rect x="13.5" y="13.5" width="6.5" height="6.5" rx="1.2"/></svg>"#,
    },
    OsDef {
        key: "pfsense",
        bg: rgb(0xEB, 0x5A, 0x28),
        preserve_colors: false,
        svg_bytes: br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M12 21s7-3.5 7-9V5l-7-2.5L5 5v7c0 5.5 7 9 7 9z"/><polyline points="9 12 11 14 15 10"/></svg>"#,
    },
    OsDef {
        key: "opnsense",
        bg: rgb(0xD9, 0x4F, 0x00),
        preserve_colors: false,
        svg_bytes: br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2"><circle cx="8.5" cy="12" r="4.5"/><circle cx="15.5" cy="12" r="4.5"/></svg>"#,
    },
    OsDef {
        key: "proxmox",
        bg: rgb(0xE5, 0x70, 0x00),
        preserve_colors: false,
        svg_bytes: br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.5" stroke-linecap="round"><line x1="6" y1="5" x2="18" y2="19"/><line x1="18" y1="5" x2="6" y2="19"/></svg>"#,
    },
    OsDef {
        key: "truenas",
        bg: rgb(0x00, 0x95, 0xD5),
        preserve_colors: false,
        svg_bytes: br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linejoin="round"><polygon points="12 3 20 7.5 20 16.5 12 21 4 16.5 4 7.5"/><line x1="12" y1="12" x2="20" y2="7.5"/><line x1="12" y1="12" x2="12" y2="21"/><line x1="12" y1="12" x2="4" y2="7.5"/></svg>"#,
    },
    OsDef {
        key: "synology",
        bg: rgb(0x14, 0x2D, 0x53),
        preserve_colors: false,
        svg_bytes: br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round"><path d="M5 9c2-3 5-3 7 0s5 3 7 0"/><path d="M5 15c2-3 5-3 7 0s5 3 7 0"/></svg>"#,
    },
    OsDef {
        key: "qnap",
        bg: rgb(0x00, 0x73, 0xBA),
        preserve_colors: false,
        svg_bytes: br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round"><circle cx="11.5" cy="11.5" r="6.5"/><line x1="16" y1="16" x2="20" y2="20"/></svg>"#,
    },
    OsDef {
        key: "kali",
        bg: rgb(0x27, 0x77, 0xBB),
        preserve_colors: false,
        svg_bytes: br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M4 17c4-6 10-8 16-6-4 1-7 4-9 8"/><path d="M9 5c2.5 1.5 4 4 4 7"/></svg>"#,
    },
    OsDef {
        key: "nixos",
        bg: rgb(0x52, 0x77, 0xC3),
        preserve_colors: false,
        svg_bytes: br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><line x1="12" y1="3" x2="12" y2="21"/><line x1="4.5" y1="7.5" x2="19.5" y2="16.5"/><line x1="4.5" y1="16.5" x2="19.5" y2="7.5"/><circle cx="12" cy="12" r="2.2" fill="currentColor"/></svg>"#,
    },
    OsDef {
        key: "oracle",
        bg: rgb(0xF8, 0x00, 0x00),
        preserve_colors: false,
        svg_bytes: br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.8"><rect x="4" y="6.5" width="16" height="11" rx="5.5"/></svg>"#,
    },
    OsDef {
        key: "amazon",
        bg: rgb(0xFF, 0x99, 0x00),
        preserve_colors: false,
        svg_bytes: br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"><path d="M5 14c4 3 10 3 14 0"/><polyline points="16 12 19 14 17 17"/></svg>"#,
    },
    OsDef {
        key: "linux",
        bg: rgb(0x2D, 0x37, 0x48),
        preserve_colors: true,
        svg_bytes: br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><circle cx="12" cy="7.2" r="3.6" fill="#FFFFFF"/><path d="M8 13c0-2 1.6-3 4-3s4 1 4 3v5c0 1.3-1.4 2-4 2s-4-.7-4-2v-5z" fill="#FFFFFF"/><circle cx="10.6" cy="6.8" r="0.7" fill="#2D3748"/><circle cx="13.4" cy="6.8" r="0.7" fill="#2D3748"/></svg>"##,
    },
    OsDef {
        key: "network",
        bg: rgb(0x07, 0x3B, 0x61),
        preserve_colors: false,
        svg_bytes: br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="12" width="18" height="7" rx="2"/><line x1="12" y1="5" x2="12" y2="12"/><polyline points="9 8 12 5 15 8"/></svg>"#,
    },
    OsDef {
        key: "embedded",
        bg: rgb(0x4A, 0x55, 0x68),
        preserve_colors: false,
        svg_bytes: br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><rect x="6" y="6" width="12" height="12" rx="2"/><rect x="9.5" y="9.5" width="5" height="5"/><line x1="9" y1="2" x2="9" y2="6"/><line x1="15" y1="2" x2="15" y2="6"/><line x1="9" y1="18" x2="9" y2="22"/><line x1="15" y1="18" x2="15" y2="22"/><line x1="2" y1="9" x2="6" y2="9"/><line x1="2" y1="15" x2="6" y2="15"/><line x1="18" y1="9" x2="22" y2="9"/><line x1="18" y1="15" x2="22" y2="15"/></svg>"#,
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

fn has_prefix_digits(haystack: &str, prefix: &str, min_digits: usize) -> bool {
    let mut start = 0;
    while let Some(pos) = haystack[start..].find(prefix) {
        let rest = &haystack[start + pos + prefix.len()..];
        let digit_count = rest.chars().take_while(|c| c.is_ascii_digit()).count();
        if digit_count >= min_digits {
            return true;
        }
        start += pos + prefix.len();
    }
    false
}

fn contains_any(haystack: &str, terms: &[&str]) -> bool {
    terms.iter().any(|t| haystack.contains(t))
}

fn detect_os_key(h: &str) -> Option<&'static str> {
    if contains_any(
        h,
        &[
            "mikrotik", "routeros", "hap-ac", "hap-ax", "hap ac", "hap ax",
        ],
    ) || has_prefix_digits(h, "rb", 3)
        || has_prefix_digits(h, "ccr", 1)
        || has_prefix_digits(h, "crs", 1)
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
    if contains_any(h, &["juniper", "junos", "srx", "qfx"]) || has_prefix_digits(h, "mx", 1) {
        return Some("juniper");
    }
    if h.contains("vyos") {
        return Some("vyos");
    }
    if h.contains("openwrt") {
        return Some("openwrt");
    }
    if contains_any(h, &["fortinet", "fortigate", "fgt"]) {
        return Some("fortinet");
    }
    if h.contains("pfsense") {
        return Some("pfsense");
    }
    if h.contains("opnsense") {
        return Some("opnsense");
    }
    if contains_any(h, &["proxmox", "pve"]) {
        return Some("proxmox");
    }
    if contains_any(h, &["truenas", "freenas"]) {
        return Some("truenas");
    }
    if contains_any(h, &["synology", "dsm"]) {
        return Some("synology");
    }
    if contains_any(h, &["qnap", "qts"]) {
        return Some("qnap");
    }
    if contains_any(h, &["archlinux", "arch"]) {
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
    if h.contains("alma") {
        return Some("alma");
    }
    if contains_any(h, &["rhel", "redhat", "red hat"]) {
        return Some("redhat");
    }
    if h.contains("fedora") {
        return Some("fedora");
    }
    if contains_any(h, &["opensuse", "suse"]) {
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
    if contains_any(h, &["windows", "win-server"]) || has_prefix_digits(h, "win", 1) {
        return Some("windows");
    }
    if contains_any(h, &["macos", "darwin", "apple"]) {
        return Some("macos");
    }
    if contains_any(h, &["raspbian", "raspberry", "rpi"]) {
        return Some("raspbian");
    }
    if h.contains("kali") {
        return Some("kali");
    }
    if h.contains("nixos") {
        return Some("nixos");
    }
    if h.contains("oracle") {
        return Some("oracle");
    }
    if contains_any(h, &["amzn", "amazon", "aws"]) {
        return Some("amazon");
    }
    if contains_any(h, &["router", "switch", "gateway", "firewall"]) {
        return Some("network");
    }
    if h.contains("linux") {
        return Some("linux");
    }
    if h.contains("dropbear") {
        return Some("embedded");
    }
    None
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
            if let Some(def) = lookup_os_def(canonical) {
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

/// Renders a crisp Lintas-matching OS badge container (or server fallback on `badge_navy`).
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
    let bg = resolved.map(|d| d.bg).unwrap_or(palette.badge_navy);
    let icon_el: Element<'a, Message> = match resolved {
        Some(def) => {
            let preserve = def.preserve_colors;
            svg(svg::Handle::from_memory(def.svg_bytes))
                .width(Length::Fixed(icon_size))
                .height(Length::Fixed(icon_size))
                .style(move |_, _| svg::Style {
                    color: if preserve { None } else { Some(Color::WHITE) },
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
                radius: radius.into(),
                ..Border::default()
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
}
