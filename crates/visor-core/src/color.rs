use std::collections::HashSet;
use std::fmt;

/// RGB color used for per-host sidebar highlights, accent borders, and subtle
/// Ghostty terminal background tinting.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

/// Curated vibrant, dark-background-friendly palette for distinguishing hosts.
pub const HOST_PALETTE: [Rgb; 10] = [
    Rgb::new(0x38, 0xBD, 0xF8), // sky / cyan (great default for local)
    Rgb::new(0xA7, 0x8B, 0xFA), // violet
    Rgb::new(0x34, 0xD3, 0x99), // emerald
    Rgb::new(0xFB, 0xBF, 0x24), // amber
    Rgb::new(0xFB, 0x71, 0x85), // rose
    Rgb::new(0x60, 0xA5, 0xFA), // cobalt
    Rgb::new(0x2D, 0xD4, 0xBF), // teal
    Rgb::new(0xFB, 0x92, 0x3C), // orange / coral
    Rgb::new(0xA3, 0xE6, 0x35), // lime
    Rgb::new(0xE8, 0x79, 0xF9), // fuchsia
];

impl Rgb {
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    /// Parse `#rrggbb` or `rrggbb`.
    pub fn parse_hex(input: &str) -> Option<Self> {
        let hex = input.trim().strip_prefix('#').unwrap_or(input.trim());
        if hex.len() != 6 {
            return None;
        }
        let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
        let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
        let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
        Some(Self { r, g, b })
    }

    pub fn to_hex(self) -> String {
        format!("#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
    }

    pub fn to_css_rgba(self, alpha: f64) -> String {
        let clamped = alpha.clamp(0.0, 1.0);
        format!("rgba({}, {}, {}, {:.3})", self.r, self.g, self.b, clamped)
    }

    /// Linearly blend `self` toward `target` by `factor` in `0.0..=1.0`.
    pub fn blend(self, target: Self, factor: f64) -> Self {
        let t = factor.clamp(0.0, 1.0);
        let inv = 1.0 - t;
        Self {
            r: ((self.r as f64 * inv) + (target.r as f64 * t)).round() as u8,
            g: ((self.g as f64 * inv) + (target.g as f64 * t)).round() as u8,
            b: ((self.b as f64 * inv) + (target.b as f64 * t)).round() as u8,
        }
    }
}

impl fmt::Display for Rgb {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
    }
}

/// Deterministic palette index from a host identifier (FNV-1a 64-bit).
pub fn deterministic_palette_index(id: &str) -> usize {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in id.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    (hash as usize) % HOST_PALETTE.len()
}

/// Pick a distinct color for `host_id`, preferring its deterministic palette slot
/// and linearly probing if another host in the current list already claimed it.
pub fn pick_host_color(host_id: &str, is_local: bool, used: &mut HashSet<Rgb>) -> Rgb {
    let start = if is_local {
        0
    } else {
        let idx = deterministic_palette_index(host_id);
        // Reserve slot 0 (sky cyan) for local unless all other slots are taken.
        if idx == 0 { 1 } else { idx }
    };

    for offset in 0..HOST_PALETTE.len() {
        let candidate = HOST_PALETTE[(start + offset) % HOST_PALETTE.len()];
        if used.insert(candidate) {
            return candidate;
        }
    }
    HOST_PALETTE[start]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_formats_hex() {
        let c = Rgb::parse_hex("#34d399").unwrap();
        assert_eq!(c, Rgb::new(0x34, 0xD3, 0x99));
        assert_eq!(c.to_hex(), "#34d399");
        assert_eq!(Rgb::parse_hex("fbbf24"), Some(Rgb::new(0xFB, 0xBF, 0x24)));
        assert_eq!(Rgb::parse_hex("#123"), None);
    }

    #[test]
    fn blends_dark_background_toward_accent() {
        let base = Rgb::new(0x14, 0x16, 0x1B);
        let emerald = Rgb::new(0x34, 0xD3, 0x99);
        let tinted = base.blend(emerald, 0.12);
        assert!(tinted.g > base.g);
        assert!(tinted.g < emerald.g);
        assert_eq!(base.blend(emerald, 0.0), base);
        assert_eq!(base.blend(emerald, 1.0), emerald);
    }

    #[test]
    fn picks_distinct_colors_across_fleet() {
        let mut used = HashSet::new();
        let local = pick_host_color("ryzen-shine", true, &mut used);
        assert_eq!(local, HOST_PALETTE[0]);

        let hosts = [
            "jimi-hendnix",
            "railbird-sf",
            "jay-lenovo",
            "mac-demarco-mini",
            "strixi-minaj",
        ];
        let mut assigned = vec![local];
        for h in hosts {
            assigned.push(pick_host_color(h, false, &mut used));
        }
        let unique: HashSet<Rgb> = assigned.iter().copied().collect();
        assert_eq!(unique.len(), assigned.len());
    }
}
