//! Which rendering engine this binary was compiled with.
//!
//! Every release ships two desktop builds from the same source: the
//! standard one on GPUI (`gpui-pre`, on by default, and the one Homebrew,
//! Scoop, winget and `.deb` carry) and a `-fast` one on GPUI Fast
//! (`gpui-fast`). They share the same app name, bundle identifier and
//! data directory, while the updater keeps each installation on the
//! variant it came from.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)] // Each build constructs only one variant outside tests.
pub enum BuildVariant {
    /// Default GPUI (`gpui-pre`): the un-suffixed files of a release.
    Standard,
    /// GPUI Fast (`gpui-fast`): the `-fast` files of a release.
    Fast,
}

impl BuildVariant {
    #[cfg(not(feature = "gpui-fast"))]
    pub const fn current() -> Self {
        Self::Standard
    }

    #[cfg(feature = "gpui-fast")]
    pub const fn current() -> Self {
        Self::Fast
    }

    /// Human-readable engine name for startup logs and About views.
    pub const fn renderer(self) -> &'static str {
        match self {
            Self::Standard => "GPUI",
            Self::Fast => "GPUI Fast",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renderer_names_match_each_variant() {
        assert_eq!(BuildVariant::Standard.renderer(), "GPUI");
        assert_eq!(BuildVariant::Fast.renderer(), "GPUI Fast");
    }

    #[cfg(not(feature = "gpui-fast"))]
    #[test]
    fn current_variant_is_standard_by_default() {
        assert_eq!(BuildVariant::current(), BuildVariant::Standard);
        assert_eq!(BuildVariant::current().renderer(), "GPUI");
    }

    #[cfg(feature = "gpui-fast")]
    #[test]
    fn current_variant_is_fast_under_gpui_fast() {
        assert_eq!(BuildVariant::current(), BuildVariant::Fast);
        assert_eq!(BuildVariant::current().renderer(), "GPUI Fast");
    }
}
