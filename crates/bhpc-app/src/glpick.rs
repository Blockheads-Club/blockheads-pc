//! Which OpenGL flavour the window asks the driver for: OpenGL ES 2.0 where it works, otherwise a desktop
//! compatibility context whose GLSL the game's shaders are translated to.
//!
//! Intel's Windows driver offers ES contexts (`WGL_EXT_create_context_es2_profile`), but in them `glDrawArrays` can
//! spin forever after a while of play (Blockheads-Club/blockheads-pc#2: UHD 630, frozen game, one core busy); its
//! desktop OpenGL runs the same game without freezing. So on Windows an Intel ES context is given up for desktop GL.

/// The modes to try in order (`true`: desktop OpenGL), from the `BHPC_GL` variable: `es` or `desktop` forces one;
/// otherwise ES first, desktop as the fallback.
pub fn modes(env: Option<&str>) -> &'static [bool] {
    match env {
        Some("desktop") => &[true],
        Some("es") => &[false],
        _ => &[false, true],
    }
}

/// An ES context from this driver is not to be used (a desktop one is tried instead), unless ES was forced.
pub fn avoid_es(windows: bool, vendor: &str, forced_es: bool) -> bool {
    windows && !forced_es && vendor.to_ascii_lowercase().contains("intel")
}

/// The log line naming the driver of the chosen context.
pub fn driver_line(desktop: bool, vendor: &str, renderer: &str, version: &str) -> String {
    let kind = if desktop { "desktop OpenGL" } else { "OpenGL ES 2.0" };
    format!("[sdl] {kind}: {renderer} ({vendor}), {version}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_variable_forces_a_mode_or_es_comes_first() {
        assert_eq!(modes(Some("desktop")), &[true]);
        assert_eq!(modes(Some("es")), &[false]);
        assert_eq!(modes(None), &[false, true]);
        assert_eq!(modes(Some("other")), &[false, true]);
    }

    #[test]
    fn only_intel_es_on_windows_is_avoided_and_forcing_es_keeps_it() {
        assert!(avoid_es(true, "Intel", false));
        assert!(avoid_es(true, "INTEL Corporation", false));
        assert!(!avoid_es(true, "Intel", true), "BHPC_GL=es keeps the ES context");
        assert!(!avoid_es(false, "Intel", false), "other hosts keep ES");
        assert!(!avoid_es(true, "NVIDIA Corporation", false));
        assert!(!avoid_es(true, "ATI Technologies Inc.", false));
    }

    #[test]
    fn the_driver_line_names_the_mode_and_the_driver() {
        assert_eq!(
            driver_line(true, "Intel", "Intel(R) UHD Graphics 630", "4.6.0 - Build 31.0"),
            "[sdl] desktop OpenGL: Intel(R) UHD Graphics 630 (Intel), 4.6.0 - Build 31.0"
        );
        assert_eq!(driver_line(false, "v", "r", "e"), "[sdl] OpenGL ES 2.0: r (v), e");
    }
}
