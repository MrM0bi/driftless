//! Installation checks only the GUI needs, added to the core's tool checks: an audio output device
//! for the player and, on Linux, the XDG desktop portal for the file dialogs.

use driftless_core::tools::Check;

pub fn checks() -> Vec<Check> {
    use cpal::traits::HostTrait;
    let audio = if cpal::default_host().default_output_device().is_some() {
        Check::found("audio output", false, "default device")
    } else {
        Check::missing("audio output", false, "no audio output device: the player stays silent", None)
    };
    std::iter::once(audio).chain(portal()).collect()
}

#[cfg(not(all(unix, not(target_os = "macos"))))]
fn portal() -> Option<Check> {
    None
}

/// The portal's FileChooser interface answers (it is only there when a backend provides it).
#[cfg(all(unix, not(target_os = "macos")))]
fn portal() -> Option<Check> {
    use driftless_core::tools::PORTAL_URL;
    use zbus::blocking::{Connection, proxy::Builder};
    use zbus::proxy::CacheProperties;
    let version = || -> zbus::Result<u32> {
        let conn = Connection::session()?;
        let p: zbus::blocking::Proxy = Builder::new(&conn)
            .destination("org.freedesktop.portal.Desktop")?
            .path("/org/freedesktop/portal/desktop")?
            .interface("org.freedesktop.portal.FileChooser")?
            .cache_properties(CacheProperties::No)
            .build()?;
        p.get_property("version")
    };
    Some(match version() {
        Ok(v) => Check::found("file dialogs", false, format!("XDG desktop portal (FileChooser version {v})")),
        Err(_) => Check::missing(
            "file dialogs",
            false,
            "no XDG desktop portal with a file chooser: the file dialogs do not open (type or drop paths \
             instead). Install xdg-desktop-portal with a backend (-gtk, -kde or -gnome)",
            Some(PORTAL_URL),
        ),
    })
}
