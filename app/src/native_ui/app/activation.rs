//! Consume the press that brings the dimmed window forward, before a control can arm a click.

use gpui_kit::{DispatchPhase, IntoElement, MouseDownEvent, Styled as _, canvas};

pub(super) fn capture_activation_press(dimmed: bool) -> impl IntoElement {
    // Register before the shell paints. A hover-based listener would miss presses on
    // occluding controls and popups. On macOS first_mouse survives a redraw after activation.
    canvas(
        |_, _, _| (),
        move |_, _, window, _| {
            window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture && (dimmed || event.first_mouse) {
                    cx.stop_propagation();
                    window.prevent_default();
                    if !window.is_window_active() {
                        window.activate_window();
                    }
                }
            });
        },
    )
    .absolute()
}

#[cfg(windows)]
pub(super) fn configure_windows_activation(window: &gpui_kit::Window, enabled: bool) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::{
        Foundation::{HWND, LPARAM, LRESULT, WPARAM},
        UI::{
            Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
            WindowsAndMessaging::{HTCLIENT, MA_ACTIVATEANDEAT, WM_MOUSEACTIVATE, WM_NCDESTROY},
        },
    };

    // GPUI's Windows backend always reports first_mouse=false. Ask Windows to eat
    // the activating client press before it activates the window or sends mouse down.
    unsafe extern "system" fn activation_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        id: usize,
        enabled: usize,
    ) -> LRESULT {
        if msg == WM_MOUSEACTIVATE && enabled != 0 && lparam as u16 == HTCLIENT as u16 {
            return MA_ACTIVATEANDEAT as LRESULT;
        }
        // SAFETY: comctl32 supplied the live window and subclass id on its owning thread.
        unsafe {
            if msg == WM_NCDESTROY {
                RemoveWindowSubclass(hwnd, Some(activation_proc), id);
            }
            DefSubclassProc(hwnd, msg, wparam, lparam)
        }
    }

    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return;
    };
    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
        return;
    };
    // SAFETY: the GPUI window owns this HWND on the UI thread. The callback is static
    // and only stores a flag. Re-registering the same callback/id updates that flag.
    let installed = unsafe {
        SetWindowSubclass(
            handle.hwnd.get() as HWND,
            Some(activation_proc),
            1,
            usize::from(enabled),
        )
    };
    if installed == 0 {
        tracing::warn!("Could not install the Windows focus-click guard.");
    }
}
