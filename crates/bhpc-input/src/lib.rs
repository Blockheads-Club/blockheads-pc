//! Input mapping (PLAN 1.7): host mouse, keyboard and window events in, guest events out.
//!
//! The crate is pure: no SDL, no JNI, no guest memory. The host feeds [`HostEvent`]s to an
//! [`InputMapper`]; the mapper emits [`GuestEvent`]s into an [`EventSink`]. Each `GuestEvent` names
//! the Java native it belongs to ([`GuestEvent::targets`]) so the JNI layer can turn it into a
//! guest call without further knowledge of the mapping.
//!
//! | Host input | Guest event |
//! |---|---|
//! | left button down / drag / up | `Window.nativeTouchesBegin` / `Move` / `End`, pointer 0 |
//! | right button drag | two-finger pan (pointers 0 and 1 move together) |
//! | wheel in a world | [`HostAction::WheelZoom`]: one camera zoom step per notch at the cursor ([`InputMapper::set_world_zoom`]) |
//! | wheel elsewhere | two-finger pinch around the cursor; ends after an idle timeout ([`InputMapper::tick`]) |
//! | Ctrl + left drag | pinch around the press point (right/up = spread) |
//! | Esc | `Window.nativeKeyDown/Up` with `KEYCODE_BACK` |
//! | other keys | `Window.nativeKeyDown/Up` with Android key codes, unless a text field has focus |
//! | text while a field has focus | `TextField.shouldChangeCharactersInRange`, `textDidChange`, `shouldReturn` |
//! | focus lost | cancels a touch in progress (no lifecycle: the game keeps running unfocused) |
//! | minimise / restore | the `Lifecycle` natives (resign active + background / foreground + become active) |
//! | resize | `SurfaceChanged` (`nativeOnSurfaceChanged` + `nativeRootGeometryChanged`) |
//! | fullscreen binding (F11) / window close | [`HostAction::ToggleFullscreen`] / [`HostAction::Quit`] |
//! | hide-buttons binding (H, not while typing) | [`HostAction::ToggleGameButtons`] |
//! | push-to-talk bindings (V, B, G, J, not while typing) | [`HostAction::Voice`] down and up (released on focus loss) |
//! | game controller | see [`pad`]: cursor, touch at the cursor, walking, zoom, pause |
//! | arrow keys, left stick | besides the above they lean the device: [`InputMapper::acceleration`] is what its accelerometer reads ([`tilt`]) |
//!
//! The long press of the game is a held left button; it needs no mapping.

pub mod event;
pub mod grid;
pub mod keymap;
mod mapper;
pub mod pad;
pub mod text;
pub mod tilt;

pub use event::{
    Bindings, EventSink, GuestEvent, HostAction, HostEvent, HostKey, Input, Lifecycle, Mods, MouseButton, Recorder,
    Target, Trigger, VoiceMode, KEYCODE_BACK,
};
pub use grid::Grid;
pub use mapper::{Config, Geometry, InputMapper};
pub use pad::{PadAxis, PadButton, PadConfig, PadEvent};
pub use tilt::{Acceleration, Tilt};

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_pad;
#[cfg(test)]
mod tests_tilt;
