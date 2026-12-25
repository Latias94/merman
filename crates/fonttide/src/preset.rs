//! OS- and display-density-aware CJK default fallback font presets.
//!
//! These presets are pure, deterministic family-name lists with no platform FFI or
//! filesystem dependencies, so they work identically across native targets and WASM.
//! Callers can inspect them directly, append them to a [`crate::FontQuery`] via
//! [`crate::FontQuery::with_cjk_fallback`], or attach a [`DisplayDensity`] to a
//! `PlatformCatalog` (when `platform-query` is enabled) so native generic-family
//! resolution follows the same density preference.

use crate::query::GenericFamily;

/// Operating-system family used to choose OS-idiomatic default CJK fallback stacks.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TargetPlatform {
    Windows,
    Apple,
    Linux,
    Android,
    HarmonyOs,
    Other,
}

impl TargetPlatform {
    /// Returns the compile-time target platform for the current binary.
    pub const fn current() -> Self {
        #[cfg(windows)]
        {
            Self::Windows
        }
        #[cfg(all(not(windows), target_vendor = "apple"))]
        {
            Self::Apple
        }
        #[cfg(all(not(windows), not(target_vendor = "apple"), target_os = "android"))]
        {
            Self::Android
        }
        #[cfg(all(
            not(windows),
            not(target_vendor = "apple"),
            target_os = "linux",
            target_env = "ohos"
        ))]
        {
            Self::HarmonyOs
        }
        #[cfg(all(
            not(windows),
            not(target_vendor = "apple"),
            not(target_os = "android"),
            any(
                all(target_os = "linux", not(target_env = "ohos")),
                target_os = "freebsd",
                target_os = "openbsd",
                target_os = "netbsd",
                target_os = "dragonfly"
            )
        ))]
        {
            Self::Linux
        }
        #[cfg(not(any(
            windows,
            target_vendor = "apple",
            target_os = "android",
            target_os = "linux",
            target_os = "freebsd",
            target_os = "openbsd",
            target_os = "netbsd",
            target_os = "dragonfly"
        )))]
        {
            Self::Other
        }
    }
}

impl Default for TargetPlatform {
    fn default() -> Self {
        Self::current()
    }
}

/// Display pixel-density bucket used to select hinting-appropriate CJK fallback stacks.
///
/// On Windows at standard DPI (`<= 120 DPI`, i.e. 100%–125% scaling), TrueType ClearType-hinted
/// system CJK fonts such as `"Microsoft YaHei"`, `"SimSun"`, `"Microsoft JhengHei"`, `"Meiryo"`,
/// and `"Malgun Gothic"` remain far sharper than CFF-outlined Pan-CJK faces such as
/// `"Noto Sans CJK SC"`. At high DPI (`>= 144 DPI`, i.e. `>= 1.5x` scaling), unhinted/modern
/// multi-weight Pan-CJK and HiDPI faces render crisply and can be prioritized ahead of legacy
/// bitmap/hinted system fonts when installed.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum DisplayDensity {
    /// Standard-DPI displays (for example 96–120 DPI / `1.0x`–`1.25x` on Windows).
    ///
    /// This is the default so 100% DPI Windows environments prefer ClearType-hinted native
    /// system CJK fonts (such as `"Microsoft YaHei"`) over `"Noto Sans CJK SC"`.
    #[default]
    Standard,
    /// High-DPI / Retina displays (`>= 144 DPI` / `>= 1.5x` scale factor).
    High,
}

impl DisplayDensity {
    /// Display DPI threshold (96 DPI * 1.5 = 144 DPI) at or above which a display is classified
    /// as [`Self::High`].
    pub const HIGH_DPI_THRESHOLD: f32 = 144.0;
    /// Display scale factor (`1.5x`) at or above which a display is classified as [`Self::High`].
    pub const HIGH_SCALE_THRESHOLD: f32 = 1.5;

    /// Classifies a logical display DPI value (`96.0` = 100% on Windows).
    ///
    /// Non-finite or non-positive values fall back to [`Self::Standard`].
    pub fn from_dpi(dpi: f32) -> Self {
        if dpi.is_finite() && dpi >= Self::HIGH_DPI_THRESHOLD {
            Self::High
        } else {
            Self::Standard
        }
    }

    /// Classifies a display scale factor (`1.0` = 100%, `1.5` = 150%, `2.0` = 200%).
    ///
    /// Non-finite or non-positive values fall back to [`Self::Standard`].
    pub fn from_scale_factor(scale_factor: f32) -> Self {
        if scale_factor.is_finite() && scale_factor >= Self::HIGH_SCALE_THRESHOLD {
            Self::High
        } else {
            Self::Standard
        }
    }
}

/// CJK writing-system / regional glyph-shape preference used for fallback presets.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CjkScript {
    /// Simplified Chinese (`zh`, `zh-Hans`, `zh-CN`, `zh-SG`).
    SimplifiedChinese,
    /// Traditional Chinese using Taiwan conventions (`zh-Hant`, `zh-TW`, `zh-Hant-TW`).
    TraditionalChinese,
    /// Traditional Chinese using Hong Kong / Macau conventions (`zh-HK`, `zh-MO`, `zh-Hant-HK`).
    TraditionalChineseHk,
    /// Japanese (`ja`, `ja-JP`).
    Japanese,
    /// Korean (`ko`, `ko-KR`).
    Korean,
}

impl CjkScript {
    /// Classifies a BCP 47 or POSIX locale tag (such as `"zh-CN"`, `"zh_Hant_HK"`, `"ja"`, or
    /// `"ko-KR"`) into a [`CjkScript`], returning `None` for non-CJK locales.
    pub fn from_language(language: &str) -> Option<Self> {
        Self::from_language_with_hant_region(language, None)
    }

    /// Like [`Self::from_language`], using `hant_region` (for example `"HK"`, `"MO"`, or `"TW"`)
    /// to disambiguate regionless Traditional Chinese (`"zh-Hant"`).
    pub fn from_language_with_hant_region(
        language: &str,
        hant_region: Option<&str>,
    ) -> Option<Self> {
        let (lang, script, region) = parse_locale_parts(language);
        let lang = lang?;
        if lang.eq_ignore_ascii_case("ja") {
            return Some(Self::Japanese);
        }
        if lang.eq_ignore_ascii_case("ko") {
            return Some(Self::Korean);
        }
        if lang.eq_ignore_ascii_case("zh") {
            if script.is_some_and(|s| s.eq_ignore_ascii_case("hant")) {
                let effective_region =
                    region.or_else(|| hant_region.map(str::trim).filter(|r| !r.is_empty()));
                return Some(match effective_region {
                    Some(r) if r.eq_ignore_ascii_case("hk") || r.eq_ignore_ascii_case("mo") => {
                        Self::TraditionalChineseHk
                    }
                    _ => Self::TraditionalChinese,
                });
            }
            return Some(Self::SimplifiedChinese);
        }
        None
    }

    /// Returns a canonical BCP 47 language tag for this CJK writing system.
    pub const fn language_tag(self) -> &'static str {
        match self {
            Self::SimplifiedChinese => "zh-Hans",
            Self::TraditionalChinese => "zh-Hant-TW",
            Self::TraditionalChineseHk => "zh-Hant-HK",
            Self::Japanese => "ja",
            Self::Korean => "ko",
        }
    }
}

/// OS- and display-density-aware CJK default fallback family preset selector.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CjkFallbackPreset {
    platform: TargetPlatform,
    density: DisplayDensity,
}

impl Default for CjkFallbackPreset {
    fn default() -> Self {
        Self::for_current_platform()
    }
}

impl CjkFallbackPreset {
    /// Creates a preset for an explicit target OS and display density.
    pub const fn new(platform: TargetPlatform, density: DisplayDensity) -> Self {
        Self { platform, density }
    }

    /// Creates a preset for the current compile-time platform at [`DisplayDensity::Standard`].
    pub const fn for_current_platform() -> Self {
        Self::new(TargetPlatform::current(), DisplayDensity::Standard)
    }

    /// Creates a preset for the current compile-time platform using a display DPI value
    /// (`96.0` = 100% on Windows).
    pub fn for_current_platform_dpi(dpi: f32) -> Self {
        Self::new(TargetPlatform::current(), DisplayDensity::from_dpi(dpi))
    }

    /// Creates a preset for the current compile-time platform using a display scale factor
    /// (`1.0` = 100%, `1.5` = 150%, `2.0` = 200%).
    pub fn for_current_platform_scale(scale_factor: f32) -> Self {
        Self::new(
            TargetPlatform::current(),
            DisplayDensity::from_scale_factor(scale_factor),
        )
    }

    /// Returns a copy of this preset targeting `platform`.
    pub const fn with_platform(mut self, platform: TargetPlatform) -> Self {
        self.platform = platform;
        self
    }

    /// Returns a copy of this preset using `density`.
    pub const fn with_density(mut self, density: DisplayDensity) -> Self {
        self.density = density;
        self
    }

    /// Returns a copy of this preset classified from `dpi`.
    pub fn with_dpi(mut self, dpi: f32) -> Self {
        self.density = DisplayDensity::from_dpi(dpi);
        self
    }

    /// Returns a copy of this preset classified from `scale_factor`.
    pub fn with_scale_factor(mut self, scale_factor: f32) -> Self {
        self.density = DisplayDensity::from_scale_factor(scale_factor);
        self
    }

    /// Returns the target OS configured for this preset.
    pub const fn platform(self) -> TargetPlatform {
        self.platform
    }

    /// Returns the display density configured for this preset.
    pub const fn density(self) -> DisplayDensity {
        self.density
    }

    /// Returns the ordered default CJK fallback font family names for `script` and `generic`.
    ///
    /// The returned slice is always non-empty and ordered from highest to lowest preference for
    /// this preset's [`TargetPlatform`] and [`DisplayDensity`].
    pub const fn families(
        self,
        script: CjkScript,
        generic: GenericFamily,
    ) -> &'static [&'static str] {
        use CjkScript::{
            Japanese, Korean, SimplifiedChinese, TraditionalChinese, TraditionalChineseHk,
        };
        use DisplayDensity::{High, Standard};
        use GenericFamily::{Cursive, Fantasy, Monospace, SansSerif, Serif, SystemUi};

        match self.platform {
            TargetPlatform::Windows => match (self.density, script, generic) {
                // Windows Standard DPI (<= 120 DPI / 100%-125%): prefer ClearType TrueType-hinted
                // native Windows CJK fonts ahead of CFF Pan-CJK fonts.
                (Standard, SimplifiedChinese, SansSerif | Fantasy) => &[
                    "Microsoft YaHei",
                    "Microsoft YaHei UI",
                    "DengXian",
                    "SimHei",
                    "Noto Sans CJK SC",
                    "Noto Sans SC",
                    "Source Han Sans SC",
                ],
                (Standard, SimplifiedChinese, SystemUi) => &[
                    "Microsoft YaHei UI",
                    "Microsoft YaHei",
                    "DengXian",
                    "SimHei",
                    "Noto Sans CJK SC",
                    "Noto Sans SC",
                ],
                (Standard, SimplifiedChinese, Serif) => &[
                    "SimSun",
                    "NSimSun",
                    "FangSong",
                    "Noto Serif CJK SC",
                    "Noto Serif SC",
                    "Source Han Serif SC",
                ],
                (Standard, SimplifiedChinese, Monospace) => {
                    &["NSimSun", "Noto Sans Mono CJK SC", "Sarasa Mono SC"]
                }
                (Standard, SimplifiedChinese, Cursive) => &[
                    "KaiTi",
                    "FangSong",
                    "LXGW WenKai",
                    "SimSun",
                    "Noto Serif CJK SC",
                ],
                (Standard, TraditionalChineseHk, SansSerif | Fantasy) => &[
                    "Microsoft JhengHei",
                    "Microsoft JhengHei UI",
                    "MingLiU_HKSCS",
                    "Noto Sans CJK HK",
                    "Noto Sans HK",
                    "Noto Sans CJK TC",
                    "Source Han Sans HK",
                ],
                (Standard, TraditionalChineseHk, SystemUi) => &[
                    "Microsoft JhengHei UI",
                    "Microsoft JhengHei",
                    "Noto Sans CJK HK",
                    "Noto Sans HK",
                    "Noto Sans CJK TC",
                ],
                (Standard, TraditionalChineseHk, Serif) => &[
                    "MingLiU_HKSCS",
                    "PMingLiU",
                    "MingLiU",
                    "Noto Serif CJK HK",
                    "Noto Serif HK",
                    "Noto Serif CJK TC",
                    "Source Han Serif HK",
                ],
                (Standard, TraditionalChineseHk, Monospace) => &[
                    "MingLiU_HKSCS",
                    "MingLiU",
                    "Noto Sans Mono CJK HK",
                    "Noto Sans Mono CJK TC",
                ],
                (Standard, TraditionalChineseHk, Cursive) => &[
                    "DFKai-SB",
                    "MingLiU_HKSCS",
                    "Noto Serif CJK HK",
                    "Noto Serif CJK TC",
                ],
                (Standard, TraditionalChinese, SansSerif | Fantasy) => &[
                    "Microsoft JhengHei",
                    "Microsoft JhengHei UI",
                    "PMingLiU",
                    "Noto Sans CJK TC",
                    "Noto Sans TC",
                    "Source Han Sans TC",
                ],
                (Standard, TraditionalChinese, SystemUi) => &[
                    "Microsoft JhengHei UI",
                    "Microsoft JhengHei",
                    "Noto Sans CJK TC",
                    "Noto Sans TC",
                ],
                (Standard, TraditionalChinese, Serif) => &[
                    "PMingLiU",
                    "MingLiU",
                    "Noto Serif CJK TC",
                    "Noto Serif TC",
                    "Source Han Serif TC",
                ],
                (Standard, TraditionalChinese, Monospace) => {
                    &["MingLiU", "Noto Sans Mono CJK TC", "Sarasa Mono TC"]
                }
                (Standard, TraditionalChinese, Cursive) => {
                    &["DFKai-SB", "PMingLiU", "Noto Serif CJK TC"]
                }
                (Standard, Japanese, SansSerif | Fantasy) => &[
                    "Meiryo",
                    "Yu Gothic",
                    "MS PGothic",
                    "Noto Sans CJK JP",
                    "Noto Sans JP",
                    "Source Han Sans JP",
                ],
                (Standard, Japanese, SystemUi) => &[
                    "Meiryo UI",
                    "Yu Gothic UI",
                    "Meiryo",
                    "Noto Sans CJK JP",
                    "Noto Sans JP",
                ],
                (Standard, Japanese, Serif) => &[
                    "MS PMincho",
                    "Yu Mincho",
                    "MS Mincho",
                    "Noto Serif CJK JP",
                    "Noto Serif JP",
                    "Source Han Serif JP",
                ],
                (Standard, Japanese, Monospace) => {
                    &["MS Gothic", "BIZ UDGothic", "Noto Sans Mono CJK JP"]
                }
                (Standard, Japanese, Cursive) => &[
                    "UD Digi Kyokasho N-R",
                    "Yu Mincho",
                    "MS PMincho",
                    "Noto Serif CJK JP",
                ],
                (Standard, Korean, SansSerif | Fantasy) => &[
                    "Malgun Gothic",
                    "Gulim",
                    "Dotum",
                    "Noto Sans CJK KR",
                    "Noto Sans KR",
                    "Source Han Sans KR",
                ],
                (Standard, Korean, SystemUi) => {
                    &["Malgun Gothic", "Gulim", "Noto Sans CJK KR", "Noto Sans KR"]
                }
                (Standard, Korean, Serif) => &[
                    "Batang",
                    "Gungsuh",
                    "Noto Serif CJK KR",
                    "Noto Serif KR",
                    "Source Han Serif KR",
                ],
                (Standard, Korean, Monospace) => {
                    &["BatangChe", "GulimChe", "Noto Sans Mono CJK KR"]
                }
                (Standard, Korean, Cursive) => &["Gungsuh", "Batang", "Noto Serif CJK KR"],

                // Windows High DPI (>= 144 DPI / >= 1.5x): prefer modern multi-weight Pan-CJK
                // faces when installed while falling back to native Windows faces (SystemUi keeps
                // native Windows UI chrome fonts first).
                (High, SimplifiedChinese, SansSerif | Fantasy) => &[
                    "Noto Sans CJK SC",
                    "Noto Sans SC",
                    "Source Han Sans SC",
                    "Microsoft YaHei",
                    "DengXian",
                    "SimHei",
                ],
                (High, SimplifiedChinese, SystemUi) => &[
                    "Microsoft YaHei UI",
                    "Microsoft YaHei",
                    "Noto Sans CJK SC",
                    "Noto Sans SC",
                    "Source Han Sans SC",
                ],
                (High, SimplifiedChinese, Serif) => &[
                    "Noto Serif CJK SC",
                    "Noto Serif SC",
                    "Source Han Serif SC",
                    "SimSun",
                    "NSimSun",
                    "FangSong",
                ],
                (High, SimplifiedChinese, Monospace) => {
                    &["Noto Sans Mono CJK SC", "Sarasa Mono SC", "NSimSun"]
                }
                (High, SimplifiedChinese, Cursive) => &[
                    "LXGW WenKai",
                    "KaiTi",
                    "FangSong",
                    "Noto Serif CJK SC",
                    "Noto Serif SC",
                ],
                (High, TraditionalChineseHk, SansSerif | Fantasy) => &[
                    "Noto Sans CJK HK",
                    "Noto Sans HK",
                    "Source Han Sans HK",
                    "Noto Sans CJK TC",
                    "Noto Sans TC",
                    "Microsoft JhengHei",
                    "Microsoft JhengHei UI",
                ],
                (High, TraditionalChineseHk, SystemUi) => &[
                    "Microsoft JhengHei UI",
                    "Microsoft JhengHei",
                    "Noto Sans CJK HK",
                    "Noto Sans HK",
                    "Noto Sans CJK TC",
                ],
                (High, TraditionalChineseHk, Serif) => &[
                    "Noto Serif CJK HK",
                    "Noto Serif HK",
                    "Source Han Serif HK",
                    "Noto Serif CJK TC",
                    "MingLiU_HKSCS",
                    "PMingLiU",
                    "MingLiU",
                ],
                (High, TraditionalChineseHk, Monospace) => &[
                    "Noto Sans Mono CJK HK",
                    "Noto Sans Mono CJK TC",
                    "MingLiU_HKSCS",
                    "MingLiU",
                ],
                (High, TraditionalChineseHk, Cursive) => &[
                    "DFKai-SB",
                    "Noto Serif CJK HK",
                    "Noto Serif CJK TC",
                    "MingLiU_HKSCS",
                ],
                (High, TraditionalChinese, SansSerif | Fantasy) => &[
                    "Noto Sans CJK TC",
                    "Noto Sans TC",
                    "Source Han Sans TC",
                    "Microsoft JhengHei",
                    "Microsoft JhengHei UI",
                ],
                (High, TraditionalChinese, SystemUi) => &[
                    "Microsoft JhengHei UI",
                    "Microsoft JhengHei",
                    "Noto Sans CJK TC",
                    "Noto Sans TC",
                    "Source Han Sans TC",
                ],
                (High, TraditionalChinese, Serif) => &[
                    "Noto Serif CJK TC",
                    "Noto Serif TC",
                    "Source Han Serif TC",
                    "PMingLiU",
                    "MingLiU",
                ],
                (High, TraditionalChinese, Monospace) => {
                    &["Noto Sans Mono CJK TC", "Sarasa Mono TC", "MingLiU"]
                }
                (High, TraditionalChinese, Cursive) => {
                    &["DFKai-SB", "Noto Serif CJK TC", "Noto Serif TC", "PMingLiU"]
                }
                (High, Japanese, SansSerif | Fantasy) => &[
                    "Noto Sans CJK JP",
                    "Noto Sans JP",
                    "Source Han Sans JP",
                    "Yu Gothic",
                    "Meiryo",
                    "MS PGothic",
                ],
                (High, Japanese, SystemUi) => &[
                    "Yu Gothic UI",
                    "Meiryo UI",
                    "Noto Sans CJK JP",
                    "Noto Sans JP",
                ],
                (High, Japanese, Serif) => &[
                    "Noto Serif CJK JP",
                    "Noto Serif JP",
                    "Source Han Serif JP",
                    "Yu Mincho",
                    "MS PMincho",
                    "MS Mincho",
                ],
                (High, Japanese, Monospace) => {
                    &["Noto Sans Mono CJK JP", "BIZ UDGothic", "MS Gothic"]
                }
                (High, Japanese, Cursive) => &[
                    "UD Digi Kyokasho N-R",
                    "Yu Mincho",
                    "Noto Serif CJK JP",
                    "Noto Serif JP",
                ],
                (High, Korean, SansSerif | Fantasy) => &[
                    "Noto Sans CJK KR",
                    "Noto Sans KR",
                    "Source Han Sans KR",
                    "Malgun Gothic",
                    "Gulim",
                    "Dotum",
                ],
                (High, Korean, SystemUi) => &[
                    "Malgun Gothic",
                    "Noto Sans CJK KR",
                    "Noto Sans KR",
                    "Source Han Sans KR",
                ],
                (High, Korean, Serif) => &[
                    "Noto Serif CJK KR",
                    "Noto Serif KR",
                    "Source Han Serif KR",
                    "Batang",
                    "Gungsuh",
                ],
                (High, Korean, Monospace) => &["Noto Sans Mono CJK KR", "BatangChe", "GulimChe"],
                (High, Korean, Cursive) => {
                    &["Gungsuh", "Noto Serif CJK KR", "Noto Serif KR", "Batang"]
                }
            },

            TargetPlatform::Apple => match (script, generic) {
                (SimplifiedChinese, SansSerif | Fantasy) => &[
                    "PingFang SC",
                    "Hiragino Sans GB",
                    "Heiti SC",
                    "Noto Sans CJK SC",
                    "Noto Sans SC",
                    "Source Han Sans SC",
                ],
                (SimplifiedChinese, SystemUi) => &[
                    "PingFang SC",
                    "Hiragino Sans GB",
                    "Heiti SC",
                    "Noto Sans CJK SC",
                    "Noto Sans SC",
                ],
                (SimplifiedChinese, Serif) => &[
                    "Songti SC",
                    "STSong",
                    "Noto Serif CJK SC",
                    "Noto Serif SC",
                    "Source Han Serif SC",
                ],
                (SimplifiedChinese, Monospace) => &["Noto Sans Mono CJK SC", "Sarasa Mono SC"],
                (SimplifiedChinese, Cursive) => {
                    &["Kaiti SC", "STKaiti", "LXGW WenKai", "Songti SC"]
                }
                (TraditionalChineseHk, SansSerif | Fantasy) => &[
                    "PingFang HK",
                    "PingFang TC",
                    "Heiti TC",
                    "Noto Sans CJK HK",
                    "Noto Sans HK",
                    "Noto Sans CJK TC",
                    "Source Han Sans HK",
                ],
                (TraditionalChineseHk, SystemUi) => &[
                    "PingFang HK",
                    "PingFang TC",
                    "Heiti TC",
                    "Noto Sans CJK HK",
                    "Noto Sans HK",
                ],
                (TraditionalChineseHk, Serif) => &[
                    "Songti TC",
                    "STSong",
                    "Noto Serif CJK HK",
                    "Noto Serif HK",
                    "Noto Serif CJK TC",
                    "Source Han Serif HK",
                ],
                (TraditionalChineseHk, Monospace) => &[
                    "Noto Sans Mono CJK HK",
                    "Noto Sans Mono CJK TC",
                    "Sarasa Mono HC",
                ],
                (TraditionalChineseHk, Cursive) => &["Kaiti TC", "Songti TC", "Noto Serif CJK HK"],
                (TraditionalChinese, SansSerif | Fantasy) => &[
                    "PingFang TC",
                    "Heiti TC",
                    "Noto Sans CJK TC",
                    "Noto Sans TC",
                    "Source Han Sans TC",
                ],
                (TraditionalChinese, SystemUi) => &[
                    "PingFang TC",
                    "Heiti TC",
                    "Noto Sans CJK TC",
                    "Noto Sans TC",
                ],
                (TraditionalChinese, Serif) => &[
                    "Songti TC",
                    "STSong",
                    "Noto Serif CJK TC",
                    "Noto Serif TC",
                    "Source Han Serif TC",
                ],
                (TraditionalChinese, Monospace) => &["Noto Sans Mono CJK TC", "Sarasa Mono TC"],
                (TraditionalChinese, Cursive) => &["Kaiti TC", "Songti TC", "Noto Serif CJK TC"],
                (Japanese, SansSerif | Fantasy) => &[
                    "Hiragino Sans",
                    "Hiragino Kaku Gothic ProN",
                    "YuGothic",
                    "Noto Sans CJK JP",
                    "Noto Sans JP",
                    "Source Han Sans JP",
                ],
                (Japanese, SystemUi) => &[
                    "Hiragino Sans",
                    "Hiragino Kaku Gothic ProN",
                    "YuGothic",
                    "Noto Sans CJK JP",
                    "Noto Sans JP",
                ],
                (Japanese, Serif) => &[
                    "Hiragino Mincho ProN",
                    "YuMincho",
                    "Noto Serif CJK JP",
                    "Noto Serif JP",
                    "Source Han Serif JP",
                ],
                (Japanese, Monospace) => &["Osaka-Mono", "Noto Sans Mono CJK JP"],
                (Japanese, Cursive) => &["YuKyokasho", "Hiragino Mincho ProN", "Noto Serif CJK JP"],
                (Korean, SansSerif | Fantasy) => &[
                    "Apple SD Gothic Neo",
                    "AppleGothic",
                    "Noto Sans CJK KR",
                    "Noto Sans KR",
                    "Source Han Sans KR",
                ],
                (Korean, SystemUi) => &[
                    "Apple SD Gothic Neo",
                    "AppleGothic",
                    "Noto Sans CJK KR",
                    "Noto Sans KR",
                ],
                (Korean, Serif) => &[
                    "AppleMyungjo",
                    "Noto Serif CJK KR",
                    "Noto Serif KR",
                    "Source Han Serif KR",
                ],
                (Korean, Monospace) => &["Noto Sans Mono CJK KR"],
                (Korean, Cursive) => &["AppleMyungjo", "Noto Serif CJK KR"],
            },

            TargetPlatform::Linux => match (script, generic) {
                (SimplifiedChinese, SansSerif | SystemUi | Fantasy) => &[
                    "Noto Sans CJK SC",
                    "Noto Sans SC",
                    "Source Han Sans SC",
                    "WenQuanYi Micro Hei",
                    "WenQuanYi Zen Hei",
                    "Droid Sans Fallback",
                ],
                (SimplifiedChinese, Serif) => &[
                    "Noto Serif CJK SC",
                    "Noto Serif SC",
                    "Source Han Serif SC",
                    "AR PL UMing CN",
                ],
                (SimplifiedChinese, Monospace) => &[
                    "Noto Sans Mono CJK SC",
                    "Sarasa Mono SC",
                    "WenQuanYi Zen Hei Mono",
                ],
                (SimplifiedChinese, Cursive) => &[
                    "AR PL UKai CN",
                    "LXGW WenKai",
                    "Noto Serif CJK SC",
                    "Noto Serif SC",
                ],
                (TraditionalChineseHk, SansSerif | SystemUi | Fantasy) => &[
                    "Noto Sans CJK HK",
                    "Noto Sans HK",
                    "Noto Sans CJK TC",
                    "Noto Sans TC",
                    "Source Han Sans HK",
                    "Source Han Sans TC",
                    "WenQuanYi Micro Hei",
                    "Droid Sans Fallback",
                ],
                (TraditionalChineseHk, Serif) => &[
                    "Noto Serif CJK HK",
                    "Noto Serif HK",
                    "Noto Serif CJK TC",
                    "Noto Serif TC",
                    "Source Han Serif HK",
                    "Source Han Serif TC",
                    "AR PL UMing HK",
                    "AR PL UMing TW",
                ],
                (TraditionalChineseHk, Monospace) => &[
                    "Noto Sans Mono CJK HK",
                    "Noto Sans Mono CJK TC",
                    "Sarasa Mono HC",
                ],
                (TraditionalChineseHk, Cursive) => &[
                    "AR PL UKai HK",
                    "AR PL UKai TW",
                    "Noto Serif CJK HK",
                    "Noto Serif CJK TC",
                ],
                (TraditionalChinese, SansSerif | SystemUi | Fantasy) => &[
                    "Noto Sans CJK TC",
                    "Noto Sans TC",
                    "Source Han Sans TC",
                    "WenQuanYi Micro Hei",
                    "WenQuanYi Zen Hei",
                    "Droid Sans Fallback",
                ],
                (TraditionalChinese, Serif) => &[
                    "Noto Serif CJK TC",
                    "Noto Serif TC",
                    "Source Han Serif TC",
                    "AR PL UMing TW",
                ],
                (TraditionalChinese, Monospace) => &["Noto Sans Mono CJK TC", "Sarasa Mono TC"],
                (TraditionalChinese, Cursive) => {
                    &["AR PL UKai TW", "Noto Serif CJK TC", "Noto Serif TC"]
                }
                (Japanese, SansSerif | SystemUi | Fantasy) => &[
                    "Noto Sans CJK JP",
                    "Noto Sans JP",
                    "Source Han Sans JP",
                    "IPAPGothic",
                    "TakaoPGothic",
                    "VL PGothic",
                    "Droid Sans Fallback",
                ],
                (Japanese, Serif) => &[
                    "Noto Serif CJK JP",
                    "Noto Serif JP",
                    "Source Han Serif JP",
                    "IPAPMincho",
                    "TakaoPMincho",
                ],
                (Japanese, Monospace) => &["Noto Sans Mono CJK JP", "IPAGothic", "VL Gothic"],
                (Japanese, Cursive) => &["Noto Serif CJK JP", "Noto Serif JP", "IPAPMincho"],
                (Korean, SansSerif | SystemUi | Fantasy) => &[
                    "Noto Sans CJK KR",
                    "Noto Sans KR",
                    "Source Han Sans KR",
                    "UnDotum",
                    "NanumGothic",
                    "Baekmuk Dotum",
                    "Droid Sans Fallback",
                ],
                (Korean, Serif) => &[
                    "Noto Serif CJK KR",
                    "Noto Serif KR",
                    "Source Han Serif KR",
                    "UnBatang",
                    "NanumMyeongjo",
                    "Baekmuk Batang",
                ],
                (Korean, Monospace) => &["Noto Sans Mono CJK KR", "NanumGothicCoding"],
                (Korean, Cursive) => &["Noto Serif CJK KR", "Noto Serif KR", "NanumMyeongjo"],
            },

            TargetPlatform::Android => match (script, generic) {
                (SimplifiedChinese, SansSerif | SystemUi | Fantasy) => {
                    &["Noto Sans CJK SC", "Noto Sans SC", "Droid Sans Fallback"]
                }
                (SimplifiedChinese, Serif | Cursive) => &["Noto Serif CJK SC", "Noto Serif SC"],
                (SimplifiedChinese, Monospace) => &["Noto Sans Mono CJK SC"],
                (TraditionalChineseHk, SansSerif | SystemUi | Fantasy) => &[
                    "Noto Sans CJK HK",
                    "Noto Sans HK",
                    "Noto Sans CJK TC",
                    "Noto Sans TC",
                    "Droid Sans Fallback",
                ],
                (TraditionalChineseHk, Serif | Cursive) => &[
                    "Noto Serif CJK HK",
                    "Noto Serif HK",
                    "Noto Serif CJK TC",
                    "Noto Serif TC",
                ],
                (TraditionalChineseHk, Monospace) => {
                    &["Noto Sans Mono CJK HK", "Noto Sans Mono CJK TC"]
                }
                (TraditionalChinese, SansSerif | SystemUi | Fantasy) => {
                    &["Noto Sans CJK TC", "Noto Sans TC", "Droid Sans Fallback"]
                }
                (TraditionalChinese, Serif | Cursive) => &["Noto Serif CJK TC", "Noto Serif TC"],
                (TraditionalChinese, Monospace) => &["Noto Sans Mono CJK TC"],
                (Japanese, SansSerif | SystemUi | Fantasy) => {
                    &["Noto Sans CJK JP", "Noto Sans JP", "Droid Sans Fallback"]
                }
                (Japanese, Serif | Cursive) => &["Noto Serif CJK JP", "Noto Serif JP"],
                (Japanese, Monospace) => &["Noto Sans Mono CJK JP"],
                (Korean, SansSerif | SystemUi | Fantasy) => {
                    &["Noto Sans CJK KR", "Noto Sans KR", "Droid Sans Fallback"]
                }
                (Korean, Serif | Cursive) => &["Noto Serif CJK KR", "Noto Serif KR"],
                (Korean, Monospace) => &["Noto Sans Mono CJK KR"],
            },

            TargetPlatform::HarmonyOs => match (script, generic) {
                (SimplifiedChinese, SansSerif | SystemUi | Fantasy) => &[
                    "HarmonyOS Sans SC",
                    "HarmonyOS Sans",
                    "Noto Sans CJK SC",
                    "Noto Sans SC",
                ],
                (SimplifiedChinese, Serif | Cursive) => {
                    &["Noto Serif CJK SC", "Noto Serif SC", "HarmonyOS Sans SC"]
                }
                (SimplifiedChinese, Monospace) => &["HarmonyOS Sans Mono", "Noto Sans Mono CJK SC"],
                (TraditionalChineseHk, SansSerif | SystemUi | Fantasy) => &[
                    "HarmonyOS Sans TC",
                    "Noto Sans CJK HK",
                    "Noto Sans HK",
                    "Noto Sans CJK TC",
                    "Noto Sans TC",
                    "HarmonyOS Sans",
                ],
                (TraditionalChineseHk, Serif | Cursive) => &[
                    "Noto Serif CJK HK",
                    "Noto Serif HK",
                    "Noto Serif CJK TC",
                    "Noto Serif TC",
                    "HarmonyOS Sans TC",
                ],
                (TraditionalChineseHk, Monospace) => &[
                    "HarmonyOS Sans Mono",
                    "Noto Sans Mono CJK HK",
                    "Noto Sans Mono CJK TC",
                ],
                (TraditionalChinese, SansSerif | SystemUi | Fantasy) => &[
                    "HarmonyOS Sans TC",
                    "HarmonyOS Sans",
                    "Noto Sans CJK TC",
                    "Noto Sans TC",
                ],
                (TraditionalChinese, Serif | Cursive) => {
                    &["Noto Serif CJK TC", "Noto Serif TC", "HarmonyOS Sans TC"]
                }
                (TraditionalChinese, Monospace) => {
                    &["HarmonyOS Sans Mono", "Noto Sans Mono CJK TC"]
                }
                (Japanese, SansSerif | SystemUi | Fantasy) => {
                    &["Noto Sans CJK JP", "Noto Sans JP", "HarmonyOS Sans"]
                }
                (Japanese, Serif | Cursive) => &["Noto Serif CJK JP", "Noto Serif JP"],
                (Japanese, Monospace) => &["HarmonyOS Sans Mono", "Noto Sans Mono CJK JP"],
                (Korean, SansSerif | SystemUi | Fantasy) => {
                    &["Noto Sans CJK KR", "Noto Sans KR", "HarmonyOS Sans"]
                }
                (Korean, Serif | Cursive) => &["Noto Serif CJK KR", "Noto Serif KR"],
                (Korean, Monospace) => &["HarmonyOS Sans Mono", "Noto Sans Mono CJK KR"],
            },

            TargetPlatform::Other => match (script, generic) {
                (SimplifiedChinese, SansSerif | SystemUi | Fantasy) => &[
                    "Noto Sans CJK SC",
                    "Noto Sans SC",
                    "Source Han Sans SC",
                    "PingFang SC",
                    "Microsoft YaHei",
                    "WenQuanYi Micro Hei",
                ],
                (SimplifiedChinese, Serif) => &[
                    "Noto Serif CJK SC",
                    "Noto Serif SC",
                    "Source Han Serif SC",
                    "Songti SC",
                    "SimSun",
                ],
                (SimplifiedChinese, Monospace) => {
                    &["Noto Sans Mono CJK SC", "Sarasa Mono SC", "NSimSun"]
                }
                (SimplifiedChinese, Cursive) => {
                    &["LXGW WenKai", "Kaiti SC", "KaiTi", "Noto Serif CJK SC"]
                }
                (TraditionalChineseHk, SansSerif | SystemUi | Fantasy) => &[
                    "Noto Sans CJK HK",
                    "Noto Sans HK",
                    "Noto Sans CJK TC",
                    "PingFang HK",
                    "Microsoft JhengHei",
                ],
                (TraditionalChineseHk, Serif) => &[
                    "Noto Serif CJK HK",
                    "Noto Serif HK",
                    "Noto Serif CJK TC",
                    "Songti TC",
                    "MingLiU_HKSCS",
                ],
                (TraditionalChineseHk, Monospace) => &[
                    "Noto Sans Mono CJK HK",
                    "Noto Sans Mono CJK TC",
                    "MingLiU_HKSCS",
                ],
                (TraditionalChineseHk, Cursive) => &[
                    "Kaiti TC",
                    "DFKai-SB",
                    "Noto Serif CJK HK",
                    "Noto Serif CJK TC",
                ],
                (TraditionalChinese, SansSerif | SystemUi | Fantasy) => &[
                    "Noto Sans CJK TC",
                    "Noto Sans TC",
                    "Source Han Sans TC",
                    "PingFang TC",
                    "Microsoft JhengHei",
                ],
                (TraditionalChinese, Serif) => &[
                    "Noto Serif CJK TC",
                    "Noto Serif TC",
                    "Source Han Serif TC",
                    "Songti TC",
                    "PMingLiU",
                ],
                (TraditionalChinese, Monospace) => {
                    &["Noto Sans Mono CJK TC", "Sarasa Mono TC", "MingLiU"]
                }
                (TraditionalChinese, Cursive) => &["Kaiti TC", "DFKai-SB", "Noto Serif CJK TC"],
                (Japanese, SansSerif | SystemUi | Fantasy) => &[
                    "Noto Sans CJK JP",
                    "Noto Sans JP",
                    "Source Han Sans JP",
                    "Hiragino Sans",
                    "Yu Gothic",
                    "Meiryo",
                ],
                (Japanese, Serif) => &[
                    "Noto Serif CJK JP",
                    "Noto Serif JP",
                    "Source Han Serif JP",
                    "Hiragino Mincho ProN",
                    "Yu Mincho",
                ],
                (Japanese, Monospace) => &[
                    "Noto Sans Mono CJK JP",
                    "Osaka-Mono",
                    "BIZ UDGothic",
                    "MS Gothic",
                ],
                (Japanese, Cursive) => &["YuKyokasho", "UD Digi Kyokasho N-R", "Noto Serif CJK JP"],
                (Korean, SansSerif | SystemUi | Fantasy) => &[
                    "Noto Sans CJK KR",
                    "Noto Sans KR",
                    "Source Han Sans KR",
                    "Apple SD Gothic Neo",
                    "Malgun Gothic",
                ],
                (Korean, Serif) => &[
                    "Noto Serif CJK KR",
                    "Noto Serif KR",
                    "Source Han Serif KR",
                    "AppleMyungjo",
                    "Batang",
                ],
                (Korean, Monospace) => &["Noto Sans Mono CJK KR", "BatangChe"],
                (Korean, Cursive) => &["AppleMyungjo", "Gungsuh", "Noto Serif CJK KR"],
            },
        }
    }

    /// Returns the default CJK fallback family names for `language` and `generic`, or `None` when
    /// `language` does not identify a CJK locale.
    pub fn families_for_language(
        self,
        language: &str,
        generic: GenericFamily,
    ) -> Option<&'static [&'static str]> {
        let script = CjkScript::from_language(language)?;
        Some(self.families(script, generic))
    }

    /// Like [`Self::families_for_language`], using `hant_region` (for example `"HK"`, `"MO"`, or
    /// `"TW"`) to disambiguate regionless Traditional Chinese (`"zh-Hant"`).
    pub fn families_for_language_with_hant_region(
        self,
        language: &str,
        hant_region: Option<&str>,
        generic: GenericFamily,
    ) -> Option<&'static [&'static str]> {
        let script = CjkScript::from_language_with_hant_region(language, hant_region)?;
        Some(self.families(script, generic))
    }
}

/// Parses BCP 47 or POSIX locale tags (accepting both `'-'` and `'_'` separators and ignoring
/// `.encoding` / `@modifier` suffixes and BCP 47 extension/private-use subtags such as `-u-ca-*`
/// or `-x-*`) into `(language, script, region)`.
pub(crate) fn parse_locale_parts(tag: &str) -> (Option<&str>, Option<&str>, Option<&str>) {
    let trimmed = tag
        .trim()
        .split(['.', '@'])
        .next()
        .unwrap_or_default()
        .trim();
    if trimmed.is_empty() {
        return (None, None, None);
    }
    let mut parts = trimmed.split(['-', '_']).filter(|part| !part.is_empty());
    let lang = parts.next();
    let mut script = None;
    let mut region = None;
    for part in parts {
        // Any single-character BCP 47 singleton (`-u-`, `-t-`, `-x-`, etc.) introduces extension
        // or private-use subtags that must never be mistaken for script or region identifiers.
        if part.len() == 1 {
            break;
        }
        if region.is_none()
            && script.is_none()
            && part.len() == 4
            && part.bytes().all(|b| b.is_ascii_alphabetic())
        {
            script = Some(part);
        } else if region.is_none()
            && ((part.len() == 2 && part.bytes().all(|b| b.is_ascii_alphabetic()))
                || (part.len() == 3 && part.bytes().all(|b| b.is_ascii_digit())))
        {
            region = Some(part);
            break;
        }
    }
    if script.is_none() && lang.is_some_and(|l| l.eq_ignore_ascii_case("zh")) {
        script = match region {
            Some(r)
                if r.eq_ignore_ascii_case("tw")
                    || r.eq_ignore_ascii_case("hk")
                    || r.eq_ignore_ascii_case("mo") =>
            {
                Some("Hant")
            }
            Some(r) if r.eq_ignore_ascii_case("cn") || r.eq_ignore_ascii_case("sg") => Some("Hans"),
            _ => None,
        };
    }
    (lang, script, region)
}

#[cfg(test)]
mod tests {
    use super::{CjkFallbackPreset, CjkScript, DisplayDensity, TargetPlatform};
    use crate::query::GenericFamily;

    #[test]
    fn dpi_and_scale_thresholds_classify_standard_vs_high_density() {
        assert_eq!(DisplayDensity::default(), DisplayDensity::Standard);
        assert_eq!(DisplayDensity::from_dpi(96.0), DisplayDensity::Standard);
        assert_eq!(DisplayDensity::from_dpi(120.0), DisplayDensity::Standard);
        assert_eq!(DisplayDensity::from_dpi(143.9), DisplayDensity::Standard);
        assert_eq!(DisplayDensity::from_dpi(144.0), DisplayDensity::High);
        assert_eq!(DisplayDensity::from_dpi(192.0), DisplayDensity::High);
        assert_eq!(DisplayDensity::from_dpi(f32::NAN), DisplayDensity::Standard);
        assert_eq!(
            DisplayDensity::from_dpi(f32::INFINITY),
            DisplayDensity::Standard
        );
        assert_eq!(DisplayDensity::from_dpi(-96.0), DisplayDensity::Standard);

        assert_eq!(
            DisplayDensity::from_scale_factor(1.0),
            DisplayDensity::Standard
        );
        assert_eq!(
            DisplayDensity::from_scale_factor(1.25),
            DisplayDensity::Standard
        );
        assert_eq!(DisplayDensity::from_scale_factor(1.5), DisplayDensity::High);
        assert_eq!(DisplayDensity::from_scale_factor(2.0), DisplayDensity::High);
        assert_eq!(
            DisplayDensity::from_scale_factor(f32::NAN),
            DisplayDensity::Standard
        );
    }

    #[test]
    fn windows_standard_dpi_prefers_cleartype_native_cjk_over_noto() {
        let std_win = CjkFallbackPreset::new(TargetPlatform::Windows, DisplayDensity::Standard);
        let sc_sans = std_win.families(CjkScript::SimplifiedChinese, GenericFamily::SansSerif);
        assert_eq!(sc_sans[0], "Microsoft YaHei");
        let yahei_idx = sc_sans
            .iter()
            .position(|&name| name == "Microsoft YaHei")
            .unwrap();
        let noto_idx = sc_sans
            .iter()
            .position(|&name| name == "Noto Sans CJK SC")
            .unwrap();
        assert!(yahei_idx < noto_idx);

        assert_eq!(
            std_win.families(CjkScript::SimplifiedChinese, GenericFamily::Serif)[0],
            "SimSun"
        );
        assert_eq!(
            std_win.families(CjkScript::SimplifiedChinese, GenericFamily::SystemUi)[0],
            "Microsoft YaHei UI"
        );
        assert_eq!(
            std_win.families(CjkScript::SimplifiedChinese, GenericFamily::Monospace)[0],
            "NSimSun"
        );
        assert_eq!(
            std_win.families(CjkScript::TraditionalChinese, GenericFamily::SansSerif)[0],
            "Microsoft JhengHei"
        );
        assert_eq!(
            std_win.families(CjkScript::Japanese, GenericFamily::SansSerif)[0],
            "Meiryo"
        );
        assert_eq!(
            std_win.families(CjkScript::Korean, GenericFamily::SansSerif)[0],
            "Malgun Gothic"
        );
    }

    #[test]
    fn windows_high_dpi_prefers_pan_cjk_while_keeping_native_ui_chrome() {
        let hi_win = CjkFallbackPreset::new(TargetPlatform::Windows, DisplayDensity::High);
        let sc_sans = hi_win.families(CjkScript::SimplifiedChinese, GenericFamily::SansSerif);
        assert_eq!(sc_sans[0], "Noto Sans CJK SC");
        assert!(sc_sans.contains(&"Microsoft YaHei"));
        assert_eq!(
            hi_win.families(CjkScript::SimplifiedChinese, GenericFamily::Serif)[0],
            "Noto Serif CJK SC"
        );
        assert_eq!(
            hi_win.families(CjkScript::SimplifiedChinese, GenericFamily::SystemUi)[0],
            "Microsoft YaHei UI"
        );
        assert_eq!(
            hi_win.families(CjkScript::Japanese, GenericFamily::SansSerif)[0],
            "Noto Sans CJK JP"
        );
        let yu_idx = hi_win
            .families(CjkScript::Japanese, GenericFamily::SansSerif)
            .iter()
            .position(|&name| name == "Yu Gothic")
            .unwrap();
        let meiryo_idx = hi_win
            .families(CjkScript::Japanese, GenericFamily::SansSerif)
            .iter()
            .position(|&name| name == "Meiryo")
            .unwrap();
        assert!(yu_idx < meiryo_idx);
    }

    #[test]
    fn all_platform_density_script_generic_combinations_are_non_empty_and_distinct() {
        let platforms = [
            TargetPlatform::Windows,
            TargetPlatform::Apple,
            TargetPlatform::Linux,
            TargetPlatform::Android,
            TargetPlatform::HarmonyOs,
            TargetPlatform::Other,
        ];
        let densities = [DisplayDensity::Standard, DisplayDensity::High];
        let scripts = [
            CjkScript::SimplifiedChinese,
            CjkScript::TraditionalChinese,
            CjkScript::TraditionalChineseHk,
            CjkScript::Japanese,
            CjkScript::Korean,
        ];
        let generics = [
            GenericFamily::Serif,
            GenericFamily::SansSerif,
            GenericFamily::Monospace,
            GenericFamily::Cursive,
            GenericFamily::Fantasy,
            GenericFamily::SystemUi,
        ];
        for platform in platforms {
            for density in densities {
                let preset = CjkFallbackPreset::new(platform, density);
                for script in scripts {
                    for generic in generics {
                        let families = preset.families(script, generic);
                        assert!(
                            !families.is_empty(),
                            "empty preset for ({platform:?}, {density:?}, {script:?}, {generic:?})"
                        );
                        for (idx, name) in families.iter().enumerate() {
                            assert!(!name.trim().is_empty());
                            assert!(
                                !families[idx + 1..]
                                    .iter()
                                    .any(|other| other.eq_ignore_ascii_case(name)),
                                "duplicate family {name:?} in ({platform:?}, {density:?}, {script:?}, {generic:?})"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn cjk_script_language_classification_handles_bcp47_posix_and_hant_region() {
        assert_eq!(
            CjkScript::from_language("zh"),
            Some(CjkScript::SimplifiedChinese)
        );
        assert_eq!(
            CjkScript::from_language("zh_CN.UTF-8"),
            Some(CjkScript::SimplifiedChinese)
        );
        assert_eq!(
            CjkScript::from_language("zh-Hans-HK"),
            Some(CjkScript::SimplifiedChinese)
        );
        assert_eq!(
            CjkScript::from_language("zh-TW"),
            Some(CjkScript::TraditionalChinese)
        );
        assert_eq!(
            CjkScript::from_language("zh-HK"),
            Some(CjkScript::TraditionalChineseHk)
        );
        assert_eq!(
            CjkScript::from_language_with_hant_region("zh-Hant", Some("hk")),
            Some(CjkScript::TraditionalChineseHk)
        );
        assert_eq!(
            CjkScript::from_language_with_hant_region("zh-Hant-u-ca-chinese", Some("MO")),
            Some(CjkScript::TraditionalChineseHk)
        );
        assert_eq!(
            CjkScript::from_language_with_hant_region("zh-Hant", None),
            Some(CjkScript::TraditionalChinese)
        );
        assert_eq!(CjkScript::from_language("ja-JP"), Some(CjkScript::Japanese));
        assert_eq!(CjkScript::from_language("ko_KR"), Some(CjkScript::Korean));
        assert_eq!(CjkScript::from_language("en-US"), None);
        assert_eq!(CjkScript::from_language(""), None);

        let apple = CjkFallbackPreset::new(TargetPlatform::Apple, DisplayDensity::High);
        assert_eq!(
            apple.families_for_language("zh-CN", GenericFamily::SansSerif),
            Some(apple.families(CjkScript::SimplifiedChinese, GenericFamily::SansSerif))
        );
        assert_eq!(
            apple.families_for_language("en-US", GenericFamily::SansSerif),
            None
        );
    }

    #[test]
    fn monospace_presets_never_place_proportional_cjk_families_ahead_of_monospace() {
        let proportional = [
            "Microsoft YaHei",
            "PingFang SC",
            "PingFang HK",
            "PingFang TC",
            "Heiti SC",
            "Heiti TC",
            "Hiragino Sans",
            "Meiryo",
            "Malgun Gothic",
            "Noto Sans CJK SC",
            "Noto Sans CJK TC",
            "Noto Sans CJK HK",
            "Noto Sans CJK JP",
            "Noto Sans CJK KR",
        ];
        for platform in [
            TargetPlatform::Windows,
            TargetPlatform::Apple,
            TargetPlatform::Linux,
            TargetPlatform::Android,
            TargetPlatform::HarmonyOs,
            TargetPlatform::Other,
        ] {
            for density in [DisplayDensity::Standard, DisplayDensity::High] {
                let preset = CjkFallbackPreset::new(platform, density);
                for script in [
                    CjkScript::SimplifiedChinese,
                    CjkScript::TraditionalChinese,
                    CjkScript::TraditionalChineseHk,
                    CjkScript::Japanese,
                    CjkScript::Korean,
                ] {
                    let families = preset.families(script, GenericFamily::Monospace);
                    for name in families {
                        assert!(
                            !proportional.contains(name),
                            "proportional font {name:?} in Monospace preset ({platform:?}, {density:?}, {script:?})"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn harmonyos_presets_prioritize_harmonyos_sans_cjk_families() {
        let ohos = CjkFallbackPreset::new(TargetPlatform::HarmonyOs, DisplayDensity::Standard);
        assert_eq!(
            ohos.families(CjkScript::SimplifiedChinese, GenericFamily::SansSerif)[0],
            "HarmonyOS Sans SC"
        );
        assert_eq!(
            ohos.families(CjkScript::TraditionalChinese, GenericFamily::SansSerif)[0],
            "HarmonyOS Sans TC"
        );
        assert_eq!(
            ohos.families(CjkScript::SimplifiedChinese, GenericFamily::Monospace)[0],
            "HarmonyOS Sans Mono"
        );
    }
}
