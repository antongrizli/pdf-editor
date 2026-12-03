use crate::SystemFontSource;

#[cfg(target_os = "macos")]
mod macos;

#[cfg(target_os = "macos")]
pub fn system_source() -> Box<dyn SystemFontSource> {
    Box::new(macos::CoreTextSource)
}

#[cfg(not(target_os = "macos"))]
pub fn system_source() -> Box<dyn SystemFontSource> {
    Box::new(crate::NoSystemFonts)
}
