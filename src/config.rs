use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;

pub const APP_TITLE: &str = "Novak Studio";
pub const APP_SUBTITLE: &str = "Помощник фотографа";
pub const PROFILE_NAME: &str = "Елена Новак";
pub const WEBSITE_URL: &str = "https://novak-elena.ru/";
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

/// GitHub repository in "owner/repo" format for update checks.
/// Update this once the GitHub repository is created and pushed.
pub const GITHUB_REPO: &str = "elycde/Novak";

// Layout metrics (DIPs), modeled after elycde
pub const SHADOW_MARGIN: f32 = 36.0;

pub const SPLASH_WIDTH: f32 = 250.0;
pub const SPLASH_HEIGHT: f32 = 264.0;
pub const SPLASH_RADIUS: f32 = 26.0;

pub const EXPANDED_WIDTH: f32 = 720.0;
pub const EXPANDED_HEIGHT: f32 = 520.0;
pub const EXPANDED_RADIUS: f32 = 16.0;

pub const CANVAS_WIDTH: f32 = EXPANDED_WIDTH + SHADOW_MARGIN * 2.0; // 792
pub const CANVAS_HEIGHT: f32 = EXPANDED_HEIGHT + SHADOW_MARGIN * 2.0; // 592

pub const SIDEBAR_WIDTH: f32 = 200.0;
pub const CARD_RADIUS: f32 = 11.0;

// Animation timings (seconds), modeled after elycde
pub const SPLASH_FADE_IN_DURATION: f32 = 0.42;
pub const SPLASH_MIN_LOAD_DURATION: f32 = 1.65;
pub const EXPAND_TO_MAIN_DURATION: f32 = 0.72;
pub const CLOSE_DURATION: f32 = 0.18;

#[inline]
pub const fn rgba(hex_rgb: u32, alpha: f32) -> D2D1_COLOR_F {
    let r = ((hex_rgb >> 16) & 0xFF) as f32 / 255.0;
    let g = ((hex_rgb >> 8) & 0xFF) as f32 / 255.0;
    let b = (hex_rgb & 0xFF) as f32 / 255.0;
    D2D1_COLOR_F { r, g, b, a: alpha }
}

// Refined obsidian + warm champagne-gold palette matching Elena's portrait
pub const BG_COLOR: D2D1_COLOR_F = rgba(0x0B0E14, 1.0);
pub const SIDEBAR_DIVIDER: D2D1_COLOR_F = rgba(0x1C2330, 0.75);
pub const ACCENT: D2D1_COLOR_F = rgba(0xE8AD7C, 1.0);
pub const ACCENT_HOVER: D2D1_COLOR_F = rgba(0xF2BD91, 1.0);
pub const ACCENT_DIM: D2D1_COLOR_F = rgba(0x2B221B, 0.85);
pub const ACCENT_TEXT_ON_BTN: D2D1_COLOR_F = rgba(0x110D0A, 1.0);

pub const TEXT_PRIMARY: D2D1_COLOR_F = rgba(0xF4F2EF, 1.0);
pub const TEXT_SECONDARY: D2D1_COLOR_F = rgba(0x8891A0, 1.0);
pub const TEXT_MUTED: D2D1_COLOR_F = rgba(0xB4BAC4, 1.0);

pub const CARD_FILL: D2D1_COLOR_F = rgba(0x10151E, 1.0);
pub const CARD_FILL_HOVER: D2D1_COLOR_F = rgba(0x161C28, 1.0);
pub const CARD_BORDER: D2D1_COLOR_F = rgba(0x1F2837, 0.85);
pub const CARD_BORDER_HOVER: D2D1_COLOR_F = rgba(0x36445C, 0.95);

pub const BTN_SECONDARY: D2D1_COLOR_F = rgba(0x18202D, 1.0);
pub const BTN_SECONDARY_HOVER: D2D1_COLOR_F = rgba(0x222D3F, 1.0);

pub const SUCCESS_COLOR: D2D1_COLOR_F = rgba(0x5CC98D, 1.0);
pub const WARNING_COLOR: D2D1_COLOR_F = rgba(0xE8B968, 1.0);
pub const ERROR_COLOR: D2D1_COLOR_F = rgba(0xE06B6B, 1.0);

pub const TRACK_COLOR: D2D1_COLOR_F = rgba(0x1B2230, 1.0);
