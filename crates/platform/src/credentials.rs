//! Windows Credential Manager (`CRED_TYPE_GENERIC`) wrapper for securely storing
//! email authorization codes / app-specific passwords.
//!
//! Per `doc/v1-plan.md` §2.1 & `doc/decisions.md` #26:
//! - Uses `CredWriteW` / `CredReadW` / `CredDeleteW` with `CRED_TYPE_GENERIC`.
//! - Enforces Windows' `CRED_MAX_CREDENTIAL_BLOB_SIZE` (`2560` bytes) limit.
//! - Secrets are never written to `settings.toml` or logs.

use std::fmt;
use std::sync::Mutex;

use windows::Win32::Foundation::ERROR_NOT_FOUND;
use windows::Win32::Security::Credentials::{
    CRED_FLAGS, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredFree,
    CredReadW, CredWriteW,
};
use windows_core::{HRESULT, PCWSTR, PWSTR};

/// Windows Credential Manager `CredentialBlob` hard limit (`CRED_MAX_CREDENTIAL_BLOB_SIZE`).
pub const MAX_CREDENTIAL_BLOB_BYTES: usize = 2560;

/// Prefix used for all Postnote generic credentials in Windows Credential Manager.
pub const MAIL_CREDENTIAL_PREFIX: &str = "Postnote/mail/";

/// Error returned by Credential Manager operations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CredentialError {
    EmptyTarget,
    SecretTooLarge {
        actual_bytes: usize,
        max_bytes: usize,
    },
    InvalidUtf8,
    Win32 {
        operation: &'static str,
        code: u32,
        message: String,
    },
}

impl fmt::Display for CredentialError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyTarget => write!(f, "凭据目标名称不能为空"),
            Self::SecretTooLarge {
                actual_bytes,
                max_bytes,
            } => write!(
                f,
                "授权码长度（{actual_bytes} 字节）超过 Windows 凭据管理器上限（{max_bytes} 字节）"
            ),
            Self::InvalidUtf8 => write!(f, "读取到的凭据内容不是有效的 UTF-8 文本"),
            Self::Win32 {
                operation,
                code,
                message,
            } => write!(f, "{operation} 失败 (0x{code:08X}): {message}"),
        }
    }
}

impl std::error::Error for CredentialError {}

/// Serialize in-process calls to Windows Credential Manager (`lsass.exe`) to prevent
/// transient concurrent-write visibility races.
static CRED_LOCK: Mutex<()> = Mutex::new(());

/// Build the canonical Windows Credential Manager target name for a mail account.
pub fn mail_credential_target(account_id: &str) -> String {
    format!("{MAIL_CREDENTIAL_PREFIX}{}", account_id.trim())
}

/// Write or overwrite a generic credential in Windows Credential Manager.
///
/// Validates `secret.len() <= 2560` bytes before calling `CredWriteW`.
pub fn write_generic_credential(
    target_name: &str,
    username: &str,
    secret: &str,
) -> Result<(), CredentialError> {
    let target = target_name.trim();
    if target.is_empty() {
        return Err(CredentialError::EmptyTarget);
    }
    let secret_bytes = secret.as_bytes();
    if secret_bytes.len() > MAX_CREDENTIAL_BLOB_BYTES {
        return Err(CredentialError::SecretTooLarge {
            actual_bytes: secret_bytes.len(),
            max_bytes: MAX_CREDENTIAL_BLOB_BYTES,
        });
    }

    let mut target_w = to_wide_null(target);
    let mut user_w = to_wide_null(username.trim());
    let mut comment_w = to_wide_null("Postnote IMAP 授权码");
    let mut blob = secret_bytes.to_vec();

    let cred = CREDENTIALW {
        Flags: CRED_FLAGS(0),
        Type: CRED_TYPE_GENERIC,
        TargetName: PWSTR(target_w.as_mut_ptr()),
        Comment: PWSTR(comment_w.as_mut_ptr()),
        LastWritten: Default::default(),
        CredentialBlobSize: blob.len() as u32,
        CredentialBlob: if blob.is_empty() {
            std::ptr::null_mut()
        } else {
            blob.as_mut_ptr()
        },
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        AttributeCount: 0,
        Attributes: std::ptr::null_mut(),
        TargetAlias: PWSTR::null(),
        UserName: if username.trim().is_empty() {
            PWSTR::null()
        } else {
            PWSTR(user_w.as_mut_ptr())
        },
    };

    let _guard = CRED_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let result = unsafe { CredWriteW(&cred, 0) };
    // Best-effort zeroize temporary secret copy in memory.
    blob.fill(0);

    result.map_err(|e| CredentialError::Win32 {
        operation: "CredWriteW",
        code: e.code().0 as u32,
        message: e.message(),
    })
}

/// Read a generic credential secret from Windows Credential Manager.
///
/// Returns `Ok(None)` when no credential exists for `target_name`.
pub fn read_generic_credential(target_name: &str) -> Result<Option<String>, CredentialError> {
    let target = target_name.trim();
    if target.is_empty() {
        return Err(CredentialError::EmptyTarget);
    }

    let _guard = CRED_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let target_w = to_wide_null(target);
    let mut cred_ptr: *mut CREDENTIALW = std::ptr::null_mut();
    let res = unsafe {
        CredReadW(
            PCWSTR(target_w.as_ptr()),
            CRED_TYPE_GENERIC,
            None,
            &mut cred_ptr,
        )
    };

    if let Err(err) = res {
        if err.code() == HRESULT::from_win32(ERROR_NOT_FOUND.0) {
            return Ok(None);
        }
        return Err(CredentialError::Win32 {
            operation: "CredReadW",
            code: err.code().0 as u32,
            message: err.message(),
        });
    }

    if cred_ptr.is_null() {
        return Ok(None);
    }

    let extracted = unsafe {
        let cred = &*cred_ptr;
        let len = cred.CredentialBlobSize as usize;
        let bytes = if len == 0 || cred.CredentialBlob.is_null() {
            Vec::new()
        } else {
            std::slice::from_raw_parts(cred.CredentialBlob, len).to_vec()
        };
        CredFree(cred_ptr.cast());
        bytes
    };

    String::from_utf8(extracted)
        .map(Some)
        .map_err(|_| CredentialError::InvalidUtf8)
}

/// Delete a generic credential from Windows Credential Manager.
///
/// Returns `Ok(true)` if deleted, `Ok(false)` if it did not exist.
pub fn delete_generic_credential(target_name: &str) -> Result<bool, CredentialError> {
    let target = target_name.trim();
    if target.is_empty() {
        return Err(CredentialError::EmptyTarget);
    }

    let _guard = CRED_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let target_w = to_wide_null(target);
    let res = unsafe { CredDeleteW(PCWSTR(target_w.as_ptr()), CRED_TYPE_GENERIC, None) };
    match res {
        Ok(()) => Ok(true),
        Err(err) if err.code() == HRESULT::from_win32(ERROR_NOT_FOUND.0) => Ok(false),
        Err(err) => Err(CredentialError::Win32 {
            operation: "CredDeleteW",
            code: err.code().0 as u32,
            message: err.message(),
        }),
    }
}

fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn unique_test_target(tag: &str) -> String {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        format!("Postnote/test/{tag}-{}-{nanos}", std::process::id())
    }

    #[test]
    fn credential_manager_write_read_overwrite_and_delete() {
        let target = unique_test_target("roundtrip");

        // Initially absent
        assert_eq!(read_generic_credential(&target).unwrap(), None);
        assert!(!delete_generic_credential(&target).unwrap());

        // Write secret & verify readback
        write_generic_credential(&target, "tester@163.com", "AUTH-CODE-987654").unwrap();
        assert_eq!(
            read_generic_credential(&target).unwrap().as_deref(),
            Some("AUTH-CODE-987654")
        );

        // Overwrite with updated secret
        write_generic_credential(&target, "tester@163.com", "UPDATED-CODE-中文-123").unwrap();
        assert_eq!(
            read_generic_credential(&target).unwrap().as_deref(),
            Some("UPDATED-CODE-中文-123")
        );

        // Delete & confirm gone
        assert!(delete_generic_credential(&target).unwrap());
        assert_eq!(read_generic_credential(&target).unwrap(), None);
    }

    #[test]
    fn credential_manager_enforces_2560_byte_limit_and_non_empty_target() {
        assert_eq!(
            write_generic_credential("   ", "u", "s"),
            Err(CredentialError::EmptyTarget)
        );
        assert_eq!(
            read_generic_credential(""),
            Err(CredentialError::EmptyTarget)
        );
        assert_eq!(
            delete_generic_credential(""),
            Err(CredentialError::EmptyTarget)
        );

        let oversized = "a".repeat(MAX_CREDENTIAL_BLOB_BYTES + 1);
        assert_eq!(
            write_generic_credential("Postnote/test/oversized", "u", &oversized),
            Err(CredentialError::SecretTooLarge {
                actual_bytes: MAX_CREDENTIAL_BLOB_BYTES + 1,
                max_bytes: MAX_CREDENTIAL_BLOB_BYTES,
            })
        );

        // Exact 2560-byte boundary succeeds and cleans up cleanly
        let target = unique_test_target("max2560");
        let exact_max = "x".repeat(MAX_CREDENTIAL_BLOB_BYTES);
        write_generic_credential(&target, "u@qq.com", &exact_max).unwrap();
        assert_eq!(
            read_generic_credential(&target).unwrap().as_deref(),
            Some(exact_max.as_str())
        );
        assert!(delete_generic_credential(&target).unwrap());
    }
}
