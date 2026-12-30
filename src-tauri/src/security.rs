use notenest_core::Protect;

pub struct WindowsAccount;

#[cfg(windows)]
impl Protect for WindowsAccount {
    fn protect(&self, plain: &[u8]) -> Option<Vec<u8>> {
        notenest_winsec::protect(plain)
    }
    fn unprotect(&self, sealed: &[u8]) -> Option<Vec<u8>> {
        notenest_winsec::unprotect(sealed)
    }
}

#[cfg(windows)]
pub use notenest_winsec::{clear_clipboard, copy_secret, good_time_for_backup, hello_secret, installed_app, set_app_id, start_unseen};

#[cfg(windows)]
pub fn set_task(app_id: &str, title: &str, argument: &str) -> Result<(), String> {
    notenest_winsec::set_task(app_id, title, argument).map_err(|e| e.to_string())
}

/// Locked notes need Windows; elsewhere the app only runs for development, without them.
#[cfg(not(windows))]
impl Protect for WindowsAccount {
    fn protect(&self, _: &[u8]) -> Option<Vec<u8>> {
        None
    }
    fn unprotect(&self, _: &[u8]) -> Option<Vec<u8>> {
        None
    }
}

#[cfg(not(windows))]
pub fn hello_secret(_: &[u8], _: bool) -> Result<[u8; 32], notenest_winsec::HelloError> {
    Err(notenest_winsec::HelloError::Unavailable)
}

#[cfg(not(windows))]
pub fn good_time_for_backup() -> bool {
    true
}

#[cfg(not(windows))]
pub fn copy_secret(_: &str) -> Option<u32> {
    None
}

#[cfg(not(windows))]
pub fn clear_clipboard(_: u32) {}

#[cfg(not(windows))]
pub fn installed_app(_: &str) -> Option<(String, String)> {
    None
}

#[cfg(not(windows))]
pub fn start_unseen(exe: &std::path::Path, argument: &str) -> std::io::Result<()> {
    std::process::Command::new(exe).arg(argument).spawn().map(drop)
}

#[cfg(not(windows))]
pub fn set_app_id(_: &str) {}

#[cfg(not(windows))]
pub fn set_task(_: &str, _: &str, _: &str) -> Result<(), String> {
    Ok(())
}
