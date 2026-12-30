//! What only Windows can do: encryption tied to the account, Windows Hello, the taskbar's tasks, and finding and starting
//! another app. Kept apart from the app so it can be type-checked for Windows on any machine.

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
    use std::ffi::c_void;
    use std::os::windows::process::CommandExt;
    use std::path::Path;
    use std::process::{Command, Stdio};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::time::Duration;

    use sha2::{Digest, Sha256};
    use windows::core::{h, w, Array, Interface, Result, HSTRING, PCWSTR};
    use windows::Networking::Connectivity::{NetworkCostType, NetworkInformation};
    use windows::Security::Credentials::{KeyCredentialCreationOption, KeyCredentialManager, KeyCredentialStatus};
    use windows::Security::Cryptography::CryptographicBuffer;
    use windows::Win32::Foundation::{LocalFree, HANDLE, HLOCAL};
    use windows::Win32::Security::Cryptography::{CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB};
    use windows::Win32::Storage::EnhancedStorage::PKEY_Title;
    use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED};
    use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, GetClipboardSequenceNumber, OpenClipboard, RegisterClipboardFormatW, SetClipboardData};
    use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
    use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_SZ};
    use windows::Win32::System::Threading::{CREATE_NEW_PROCESS_GROUP, DETACHED_PROCESS};
    use windows::Win32::UI::Shell::Common::{IObjectArray, IObjectCollection};
    use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
    use windows::Win32::UI::Shell::{
        DestinationList, EnumerableObjectCollection, ICustomDestinationList, IShellLinkW, SetCurrentProcessExplicitAppUserModelID, ShellLink,
    };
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

    /// Ties the window to the shortcut the installer made, which carries the same ID. Without it, an app opened some
    /// other way would sit apart on the taskbar, without its tasks. Call before there is a window.
    pub fn set_app_id(id: &str) {
        let _ = unsafe { SetCurrentProcessExplicitAppUserModelID(&HSTRING::from(id)) };
    }

    /// Puts one task on the app's right-click menu on the taskbar and in Start, which opens the app with `argument`.
    pub fn set_task(app_id: &str, title: &str, argument: &str) -> Result<()> {
        let (app_id, title, argument) = (HSTRING::from(app_id), title.to_owned(), HSTRING::from(argument));
        let exe = HSTRING::from(std::env::current_exe()?.as_path());
        // A thread of its own, as this needs COM set up in a way the caller's may not be.
        let work = std::thread::spawn(move || unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
            let done = commit_task(&app_id, &title, &exe, &argument);
            CoUninitialize();
            done
        });
        work.join().unwrap_or_else(|_| Err(windows::Win32::Foundation::E_FAIL.into()))
    }

    unsafe fn commit_task(app_id: &HSTRING, title: &str, exe: &HSTRING, argument: &HSTRING) -> Result<()> {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.SetPath(exe)?;
        link.SetArguments(argument)?;
        link.SetIconLocation(exe, 0)?;
        let properties: IPropertyStore = link.cast()?;
        properties.SetValue(&PKEY_Title, &PROPVARIANT::from(title))?;
        properties.Commit()?;

        let tasks: IObjectCollection = CoCreateInstance(&EnumerableObjectCollection, None, CLSCTX_INPROC_SERVER)?;
        tasks.AddObject(&link)?;
        let list: ICustomDestinationList = CoCreateInstance(&DestinationList, None, CLSCTX_INPROC_SERVER)?;
        list.SetAppID(app_id)?;
        let mut slots = 0;
        let _removed: IObjectArray = list.BeginList(&mut slots)?;
        list.AddUserTasks(&tasks)?;
        list.CommitList()
    }

    fn registry_text(key: &HSTRING, value: PCWSTR) -> Option<String> {
        let mut size = 0u32;
        let sized = unsafe { RegGetValueW(HKEY_CURRENT_USER, key, value, RRF_RT_REG_SZ, None, None, Some(&mut size)) };
        sized.ok().ok()?;
        let mut text = vec![0u16; (size as usize).div_ceil(2)];
        let read = unsafe { RegGetValueW(HKEY_CURRENT_USER, key, value, RRF_RT_REG_SZ, None, Some(text.as_mut_ptr().cast::<c_void>()), Some(&mut size)) };
        read.ok().ok()?;
        let end = text.iter().position(|c| *c == 0).unwrap_or(text.len());
        Some(String::from_utf16_lossy(&text[..end]))
    }

    /// Where an app installed for this person is, and its version, as its installer wrote them.
    pub fn installed_app(name: &str) -> Option<(String, String)> {
        let key = HSTRING::from(format!("Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\{name}"));
        Some((registry_text(&key, w!("InstallLocation"))?, registry_text(&key, w!("DisplayVersion"))?))
    }

    /// Starts a program that goes on without this one, and without a console. It runs from its own folder, so that
    /// this app's can still be replaced.
    pub fn start_unseen(exe: &Path, argument: &str) -> std::io::Result<()> {
        let mut command = Command::new(exe);
        command.arg(argument).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        if let Some(folder) = exe.parent() {
            command.current_dir(folder);
        }
        command.creation_flags(DETACHED_PROCESS.0 | CREATE_NEW_PROCESS_GROUP.0).spawn().map(drop)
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
