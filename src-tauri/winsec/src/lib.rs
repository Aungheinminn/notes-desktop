//! What locked notes need from Windows: encryption tied to the account, and Windows Hello. Kept apart from the app so
//! it can be type-checked for Windows on any machine.

use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum HelloError {
    /// Windows Hello isn't set up on this PC.
    Unavailable,
    Cancelled,
    Failed,
}

impl fmt::Display for HelloError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(match self {
            HelloError::Unavailable => "unavailable",
            HelloError::Cancelled => "cancelled",
            HelloError::Failed => "failed",
        })
    }
}

#[cfg(windows)]
pub use imp::*;

#[cfg(windows)]
mod imp {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::time::Duration;

    use sha2::{Digest, Sha256};
    use windows::core::{h, w, Array, Result, HSTRING, PCWSTR};
    use windows::Networking::Connectivity::{NetworkCostType, NetworkInformation};
    use windows::Security::Credentials::{KeyCredentialCreationOption, KeyCredentialManager, KeyCredentialStatus};
    use windows::Security::Cryptography::CryptographicBuffer;
    use windows::Win32::Foundation::{LocalFree, HANDLE, HLOCAL};
    use windows::Win32::Security::Cryptography::{CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB};
    use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, GetClipboardSequenceNumber, OpenClipboard, RegisterClipboardFormatW, SetClipboardData};
    use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
    use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, SetForegroundWindow};

    use super::HelloError;

    const CREDENTIAL: &HSTRING = h!("Notenest locked notes");

    /// Reads and frees what a DPAPI call allocated.
    unsafe fn take(blob: CRYPT_INTEGER_BLOB) -> Vec<u8> {
        let bytes = std::slice::from_raw_parts(blob.pbData, blob.cbData as usize).to_vec();
        LocalFree(Some(HLOCAL(blob.pbData.cast())));
        bytes
    }

    fn blob(data: &[u8]) -> CRYPT_INTEGER_BLOB {
        CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr().cast_mut() }
    }

    /// Encrypts for the signed-in Windows account.
    pub fn protect(plain: &[u8]) -> Option<Vec<u8>> {
        let mut out = CRYPT_INTEGER_BLOB::default();
        unsafe {
            CryptProtectData(&blob(plain), PCWSTR::null(), None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out).ok()?;
            Some(take(out))
        }
    }

    pub fn unprotect(sealed: &[u8]) -> Option<Vec<u8>> {
        let mut out = CRYPT_INTEGER_BLOB::default();
        unsafe {
            CryptUnprotectData(&blob(sealed), None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out).ok()?;
            Some(take(out))
        }
    }

    const UNICODE_TEXT: u32 = 13;
    /// Below this a battery counts as low.
    const LOW_BATTERY: u8 = 20;

    /// Whether a backup nobody asked for may run now: not on a connection that charges by use, nor on a low battery.
    pub fn good_time_for_backup() -> bool {
        let unmetered = NetworkInformation::GetInternetConnectionProfile()
            .and_then(|p| p.GetConnectionCost())
            .and_then(|c| c.NetworkCostType())
            .is_ok_and(|cost| cost == NetworkCostType::Unrestricted);
        let mut power = SYSTEM_POWER_STATUS::default();
        // 255 is a PC that doesn't know, most often one without a battery.
        let charged = unsafe { GetSystemPowerStatus(&mut power) }.is_err() || power.ACLineStatus == 1 || power.BatteryLifePercent > LOW_BATTERY;
        unmetered && charged
    }

    unsafe fn put_on_clipboard(format: u32, bytes: &[u8]) -> Result<()> {
        let memory = GlobalAlloc(GMEM_MOVEABLE, bytes.len())?;
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), GlobalLock(memory).cast(), bytes.len());
        let _ = GlobalUnlock(memory);
        // Windows owns the memory from here.
        SetClipboardData(format, Some(HANDLE(memory.0))).map(drop)
    }

    /// Copies text and asks Windows to keep it out of the clipboard history and off other devices. Returns a number
    /// for `clear_clipboard`.
    pub fn copy_secret(text: &str) -> Option<u32> {
        let wide: Vec<u8> = text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
        unsafe {
            OpenClipboard(None).ok()?;
            let copied = EmptyClipboard().and_then(|()| {
                put_on_clipboard(UNICODE_TEXT, &wide)?;
                for format in [w!("CanIncludeInClipboardHistory"), w!("CanUploadToCloudClipboard"), w!("ExcludeClipboardContentFromMonitorProcessing")] {
                    put_on_clipboard(RegisterClipboardFormatW(format), &0u32.to_le_bytes())?;
                }
                Ok(())
            });
            let _ = CloseClipboard();
            copied.ok()?;
            Some(GetClipboardSequenceNumber())
        }
    }

    /// Empties the clipboard, unless something else was copied since `copy_secret`.
    pub fn clear_clipboard(copied: u32) {
        unsafe {
            if GetClipboardSequenceNumber() == copied && OpenClipboard(None).is_ok() {
                let _ = EmptyClipboard();
                let _ = CloseClipboard();
            }
        }
    }

    pub fn hello_available() -> bool {
        KeyCredentialManager::IsSupportedAsync().and_then(|op| op.join()).unwrap_or(false)
    }

    /// Asks for the person's face, fingerprint or Windows PIN and returns a secret that can't be made without it. The
    /// key behind it stays inside Windows Hello; its signature over the same `challenge` is always the same, so its
    /// hash can serve as an encryption key. Blocks until the person answers.
    pub fn hello_secret(challenge: &[u8], create: bool) -> std::result::Result<[u8; 32], HelloError> {
        if !hello_available() {
            return Err(HelloError::Unavailable);
        }
        let raise = RaisePrompt::start();
        let signature = sign(challenge, create);
        drop(raise);
        match signature {
            Ok(Ok(bytes)) => Ok(Sha256::digest(bytes).into()),
            Ok(Err(status)) => Err(match status {
                KeyCredentialStatus::UserCanceled | KeyCredentialStatus::UserPrefersPassword => HelloError::Cancelled,
                _ => HelloError::Failed,
            }),
            Err(_) => Err(HelloError::Failed),
        }
    }

    fn sign(challenge: &[u8], create: bool) -> Result<std::result::Result<Vec<u8>, KeyCredentialStatus>> {
        let mut found = KeyCredentialManager::OpenAsync(CREDENTIAL)?.join()?;
        if create && found.Status()? == KeyCredentialStatus::NotFound {
            found = KeyCredentialManager::RequestCreateAsync(CREDENTIAL, KeyCredentialCreationOption::FailIfExists)?.join()?;
        }
        if found.Status()? != KeyCredentialStatus::Success {
            return Ok(Err(found.Status()?));
        }
        let data = CryptographicBuffer::CreateFromByteArray(challenge)?;
        let signed = found.Credential()?.RequestSignAsync(&data)?.join()?;
        if signed.Status()? != KeyCredentialStatus::Success {
            return Ok(Err(signed.Status()?));
        }
        let mut bytes = Array::<u8>::new();
        CryptographicBuffer::CopyToByteArray(&signed.Result()?, &mut bytes)?;
        Ok(Ok(bytes.to_vec()))
    }

    /// Windows can open its prompt behind an app that isn't from the Store, where it looks like nothing happened.
    struct RaisePrompt(Arc<AtomicBool>);

    impl RaisePrompt {
        fn start() -> RaisePrompt {
            let stop = Arc::new(AtomicBool::new(false));
            let stopped = stop.clone();
            std::thread::spawn(move || {
                for _ in 0..20 {
                    std::thread::sleep(Duration::from_millis(250));
                    if stopped.load(Ordering::Relaxed) {
                        return;
                    }
                    if let Ok(prompt) = unsafe { FindWindowW(w!("Credential Dialog Xaml Host"), None) } {
                        let _ = unsafe { SetForegroundWindow(prompt) };
                        return;
                    }
                }
            });
            RaisePrompt(stop)
        }
    }

    impl Drop for RaisePrompt {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Relaxed);
        }
    }
}
