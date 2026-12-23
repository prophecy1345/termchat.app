//! Everything a termchat client does besides drawing: the relay transport, the
//! app data and its file, password rules (ADR-011). The TUI and the Android
//! app are shells over this crate.

pub mod ai;
#[cfg(not(target_os = "android"))]
pub mod board;
pub mod contact_icons;
pub mod data;
pub mod emoji;
pub mod engine;
pub mod icons;
pub mod lora;
pub mod markdown;
#[cfg(not(target_os = "android"))]
mod mdns;
mod nearby;
pub mod notify;
pub mod password;
pub mod picture;
pub mod reactions;
mod relay;
pub mod settings;
pub mod ssh;
pub mod themes;

pub use engine::{
    CarryRead, DeviceWrapper, Engine, Happened, NEW_DEVICE_NICKNAME, RelayEvent, Setup, Unlocked,
    clean, device_state_lost,
};
pub use nearby::Bind as BindSocket;
pub use relay::*;

/// Keys must not end up in a core file after a crash.
pub fn no_core_dumps() {
    #[cfg(unix)]
    {
        use rustix::process::{Resource, Rlimit, setrlimit};
        let _ = setrlimit(
            Resource::Core,
            Rlimit {
                current: Some(0),
                maximum: Some(0),
            },
        );
    }
}
