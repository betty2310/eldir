//! The icon in the Dock or the taskbar, as the user picks it in Settings.
//!
//! The app package has the dark icon, so the system shows it while the app
//! does not run. While the app runs:
//!
//! - macOS: the Dock shows the chosen icon.
//! - Windows: the window gets the chosen icon of the exe (icon resource 1 or
//!   2), which the taskbar and Alt-Tab show. A button pinned to the taskbar
//!   keeps the icon of its shortcut.
//! - Linux on X11: the window gets the chosen icon. A dock that shows the
//!   icon of `eldir.desktop` instead, such as the one of GNOME, keeps the
//!   dark icon. On Wayland an app cannot set its icon through GPUI.

use gpui_kit::{App, Window};

use crate::settings::{AppIcon, Settings};

/// The tile of each icon at 4x, for Settings and the X11 window.
pub fn tile(icon: AppIcon) -> &'static [u8] {
    match icon {
        AppIcon::Dark => include_bytes!("../../assets/app-icon-dark.png"),
        AppIcon::Light => include_bytes!("../../assets/app-icon-light.png"),
    }
}

/// Shows the chosen icon. When the system refuses, the icon stays as it is.
pub fn show(window: &Window, cx: &App) {
    platform::show(cx.global::<Settings>().app_icon, window);
}

#[cfg(target_os = "macos")]
mod platform {
    use gpui_kit::Window;
    use objc2::{AllocAnyThread as _, MainThreadMarker};
    use objc2_app_kit::{NSApplication, NSImage};
    use objc2_foundation::NSData;

    use crate::settings::AppIcon;

    /// The light icon on Apple's icon grid, as the dark one in the bundle.
    const DOCK_LIGHT: &[u8] = include_bytes!("../../assets/dock-icon-light.png");

    pub fn show(icon: AppIcon, _: &Window) {
        let Some(main_thread) = MainThreadMarker::new() else {
            return;
        };
        let image = match icon {
            // No image shows the icon of the bundle.
            AppIcon::Dark => None,
            AppIcon::Light => {
                NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(DOCK_LIGHT))
            }
        };
        // SAFETY: AppKit takes nil to show the icon of the bundle again.
        unsafe {
            NSApplication::sharedApplication(main_thread).setApplicationIconImage(image.as_deref())
        };
    }
}

#[cfg(windows)]
mod platform {
    use gpui_kit::Window;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetSystemMetrics, ICON_BIG, ICON_SMALL, IMAGE_ICON, LR_SHARED, LoadImageW, SM_CXICON,
        SM_CXSMICON, SendMessageW, WM_SETICON,
    };
    use windows::core::PCWSTR;

    use crate::settings::AppIcon;

    pub fn show(icon: AppIcon, window: &Window) {
        // The trait method: `Window` has its own `window_handle` for GPUI.
        let Ok(handle) = HasWindowHandle::window_handle(window) else {
            return;
        };
        let RawWindowHandle::Win32(handle) = handle.as_raw() else {
            return;
        };
        let Ok(module) = (unsafe { GetModuleHandleW(None) }) else {
            return;
        };
        // packaging/windows/eldir.rc
        let resource = match icon {
            AppIcon::Dark => 1,
            AppIcon::Light => 2,
        };
        let window = HWND(handle.hwnd.get() as _);
        for (kind, metric) in [(ICON_BIG, SM_CXICON), (ICON_SMALL, SM_CXSMICON)] {
            // SAFETY: a shared icon of this exe lives as long as the process.
            unsafe {
                let size = GetSystemMetrics(metric);
                let Ok(image) = LoadImageW(
                    Some(module.into()),
                    PCWSTR(resource as _),
                    IMAGE_ICON,
                    size,
                    size,
                    LR_SHARED,
                ) else {
                    continue;
                };
                SendMessageW(
                    window,
                    WM_SETICON,
                    Some(WPARAM(kind as usize)),
                    Some(LPARAM(image.0 as isize)),
                );
            }
        }
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use gpui_kit::Window;
    use raw_window_handle::{
        HasDisplayHandle as _, HasWindowHandle, RawDisplayHandle, RawWindowHandle,
    };
    use x11rb::connection::Connection as _;
    use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _, PropMode};
    use x11rb::wrapper::ConnectionExt as _;
    use x11rb::xcb_ffi::XCBConnection;

    use crate::settings::AppIcon;

    pub fn show(icon: AppIcon, window: &Window) {
        // The trait method: `Window` has its own `window_handle` for GPUI.
        let (Ok(handle), Ok(display)) = (
            HasWindowHandle::window_handle(window),
            window.display_handle(),
        ) else {
            return;
        };
        let (RawWindowHandle::Xcb(handle), RawDisplayHandle::Xcb(display)) =
            (handle.as_raw(), display.as_raw())
        else {
            return;
        };
        let Some(connection) = display.connection else {
            return;
        };
        let Ok(tile) =
            image::load_from_memory_with_format(super::tile(icon), image::ImageFormat::Png)
        else {
            return;
        };
        // 2x of the pixel art, so the property stays small.
        let tile = image::imageops::resize(&tile, 128, 128, image::imageops::FilterType::Nearest);
        // _NET_WM_ICON: width, height, then one ARGB value for each pixel.
        let mut data = vec![tile.width(), tile.height()];
        data.extend(
            tile.pixels()
                .map(|p| u32::from_le_bytes([p[2], p[1], p[0], p[3]])),
        );
        // SAFETY: GPUI keeps its connection open while the window lives, and
        // this one does not close it.
        let Ok(xcb) =
            (unsafe { XCBConnection::from_raw_xcb_connection(connection.as_ptr(), false) })
        else {
            return;
        };
        let Some(atom) = xcb
            .intern_atom(false, b"_NET_WM_ICON")
            .ok()
            .and_then(|cookie| cookie.reply().ok())
        else {
            return;
        };
        let _ = xcb.change_property32(
            PropMode::REPLACE,
            handle.window.get(),
            atom.atom,
            AtomEnum::CARDINAL,
            &data,
        );
        let _ = xcb.flush();
    }
}

#[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
mod platform {
    pub fn show(_: crate::settings::AppIcon, _: &gpui_kit::Window) {}
}
