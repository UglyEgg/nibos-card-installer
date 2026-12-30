pub mod backend;
pub mod backup;
#[cfg(target_os = "linux")]
pub mod broker;
pub mod desktop_card;
#[cfg(not(target_os = "linux"))]
pub use platform::unavailable::broker;
pub mod cancel;
pub mod compat;
pub mod eject;
#[cfg(target_os = "linux")]
pub mod helper;
#[cfg(not(target_os = "linux"))]
pub use platform::unavailable::helper;
pub mod image;
pub mod operation;
pub mod platform;
pub mod progress;
pub mod protocol;
pub mod provision;
pub mod release;
pub mod target;
pub mod write;

pub mod native_backup;
pub mod native_backup_stream;
pub mod native_eject;
pub mod native_eject_stream;
pub mod native_install;

pub mod media_policy;

pub mod native_transaction;

pub mod native_stream;

#[cfg(any(windows, target_os = "macos", test))]
pub(crate) mod native_backup_client;
#[cfg(any(windows, target_os = "macos", test))]
pub(crate) mod native_client;
#[cfg(any(windows, target_os = "macos", test))]
pub(crate) mod native_eject_client;

#[cfg(all(unix, any(target_os = "macos", test)))]
pub mod native_unix;
