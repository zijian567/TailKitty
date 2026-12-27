//! Cross-platform OS-native single-instance lock:
//! - macOS: non-blocking `flock(LOCK_EX | LOCK_NB)` on `~/Library/Application Support/space.aimouse.pawcursor/.instance.lock`
//! - Windows: `CreateMutexW("Local\\PawCursorV2SingleInstance")` with `ERROR_ALREADY_EXISTS` check
//!
//! Released deterministically on `Drop` (and automatically by the OS kernel if the process crashes).

#[cfg(unix)]
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstanceLockError {
    AlreadyRunning,
    OsError(String),
}

impl std::fmt::Display for InstanceLockError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            InstanceLockError::AlreadyRunning => {
                write!(f, "Another PawCursor instance is already running")
            }
            InstanceLockError::OsError(msg) => write!(f, "Single-instance lock error: {msg}"),
        }
    }
}

#[cfg(unix)]
pub struct SingleInstanceGuard {
    file: std::fs::File,
}

#[cfg(unix)]
impl SingleInstanceGuard {
    pub fn acquire_default() -> Result<Self, InstanceLockError> {
        let dir = crate::settings_store::app_data_dir()
            .ok_or_else(|| InstanceLockError::OsError("Cannot resolve app data dir".into()))?;
        Self::acquire_at_path(&dir.join(".instance.lock"))
    }

    pub fn acquire_at_path(path: &Path) -> Result<Self, InstanceLockError> {
        use std::os::unix::io::AsRawFd;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| InstanceLockError::OsError(e.to_string()))?;
        }
        let file = std::fs::OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(path)
            .map_err(|e| InstanceLockError::OsError(e.to_string()))?;
        let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        if rc != 0 {
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() == Some(libc::EWOULDBLOCK)
                || err.raw_os_error() == Some(libc::EAGAIN)
            {
                return Err(InstanceLockError::AlreadyRunning);
            }
            return Err(InstanceLockError::OsError(err.to_string()));
        }
        Ok(Self { file })
    }
}

#[cfg(unix)]
impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        use std::os::unix::io::AsRawFd;
        unsafe {
            let _ = libc::flock(self.file.as_raw_fd(), libc::LOCK_UN);
        }
    }
}

#[cfg(target_os = "windows")]
pub struct SingleInstanceGuard {
    handle: windows::Win32::Foundation::HANDLE,
}

#[cfg(target_os = "windows")]
impl SingleInstanceGuard {
    pub fn acquire_default() -> Result<Self, InstanceLockError> {
        Self::acquire_named("Local\\PawCursorV2SingleInstance")
    }

    pub fn acquire_named(name: &str) -> Result<Self, InstanceLockError> {
        use windows::core::PCWSTR;
        use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS};
        use windows::Win32::System::Threading::CreateMutexW;
        let wide: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
        unsafe {
            let handle = CreateMutexW(None, false, PCWSTR(wide.as_ptr()))
                .map_err(|e| InstanceLockError::OsError(e.to_string()))?;
            if GetLastError() == ERROR_ALREADY_EXISTS {
                let _ = CloseHandle(handle);
                return Err(InstanceLockError::AlreadyRunning);
            }
            Ok(Self { handle })
        }
    }
}

#[cfg(target_os = "windows")]
impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        use windows::Win32::Foundation::CloseHandle;
        if !self.handle.is_invalid() {
            unsafe {
                let _ = CloseHandle(self.handle);
            }
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn flock_prevents_second_instance_and_allows_reacquire_after_drop() {
        let path = std::env::temp_dir().join(format!(
            "pawcursor_m4_lock_test_{}.lock",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);

        let guard1 = SingleInstanceGuard::acquire_at_path(&path).expect("first lock succeeds");
        let second = SingleInstanceGuard::acquire_at_path(&path);
        assert!(matches!(second, Err(InstanceLockError::AlreadyRunning)));

        drop(guard1);
        let guard2 = SingleInstanceGuard::acquire_at_path(&path).expect("reacquire after drop");
        drop(guard2);
        let _ = std::fs::remove_file(&path);
    }
}
