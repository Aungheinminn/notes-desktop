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
pub use notenest_winsec::hello_secret;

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
