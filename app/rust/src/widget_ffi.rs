//! Plain C entry points for home-screen widgets on iOS (found with dlsym by the widget intent).
//!
//! Interactive widgets run an `AudioPlaybackIntent` inside the app's process; the intent calls
//! these directly, so a tap works even when Flutter's UI isn't on screen. Android widgets don't
//! need this: they send standard media-button intents to the audio service.
//!
//! Every function returns 1 when the command reached the engine and 0 when the engine isn't
//! running (the app was never opened since launch), so the caller can open the app instead.

use std::os::raw::c_int;

pub const HEARTH_TOGGLE: c_int = 0;
pub const HEARTH_PLAY: c_int = 1;
pub const HEARTH_PAUSE: c_int = 2;
pub const HEARTH_NEXT: c_int = 3;
pub const HEARTH_PREVIOUS: c_int = 4;

/// Run a transport command: 0 toggle, 1 play, 2 pause, 3 next, 4 previous.
#[no_mangle]
pub extern "C" fn hearth_widget_command(command: c_int) -> c_int {
    let Some(core) = crate::api::hearth::running_core() else { return 0 };
    let p = core.player();
    match command {
        HEARTH_TOGGLE => p.toggle_pause(),
        HEARTH_PLAY => p.play(),
        HEARTH_PAUSE => p.pause(),
        HEARTH_NEXT => p.next(),
        HEARTH_PREVIOUS => p.previous(),
        _ => return 0,
    }
    1
}

/// 1 when playing, 0 otherwise (paused, stopped or engine not running).
#[no_mangle]
pub extern "C" fn hearth_is_playing() -> c_int {
    crate::api::hearth::running_core()
        .map(|c| c.status().state == hearth_core::engine::PlaybackState::Playing)
        .unwrap_or(false) as c_int
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_without_an_engine_report_not_running() {
        assert_eq!(hearth_widget_command(HEARTH_TOGGLE), 0);
        assert_eq!(hearth_is_playing(), 0);
        assert_eq!(hearth_widget_command(99), 0);
    }
}
