//! Small Windows DPAPI adapter for opaque credential payloads.
//!
//! The adapter deliberately does not define persistence or settings semantics.
//! Callers own where the protected bytes are stored and are responsible for
//! deciding which payload they represent.

/// Protect an opaque payload with the current Windows user's DPAPI key.
pub fn protect(payload: &[u8]) -> Result<Vec<u8>, String> {
    #[cfg(windows)]
    {
        protect_windows(payload)
    }

    #[cfg(not(windows))]
    {
        let _ = payload;
        Err("Windows DPAPI is unavailable on this platform".to_owned())
    }
}

/// Unprotect an opaque DPAPI payload for the current Windows user.
pub fn unprotect(protected: &[u8]) -> Result<Vec<u8>, String> {
    #[cfg(windows)]
    {
        unprotect_windows(protected)
    }

    #[cfg(not(windows))]
    {
        let _ = protected;
        Err("Windows DPAPI is unavailable on this platform".to_owned())
    }
}

#[cfg(windows)]
mod windows_impl {
    use std::ptr;

    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    };
    use windows::core::PCWSTR;

    struct LocalBlob(CRYPT_INTEGER_BLOB);

    impl LocalBlob {
        fn new() -> Self {
            Self(CRYPT_INTEGER_BLOB::default())
        }

        fn into_vec(mut self, operation: &str) -> Result<Vec<u8>, String> {
            let length = self.0.cbData as usize;
            let pointer = self.0.pbData;

            if length != 0 && pointer.is_null() {
                return Err(format!("DPAPI {operation} returned a null payload"));
            }

            let result = if length == 0 {
                Ok(Vec::new())
            } else {
                // DPAPI owns this buffer and documents LocalFree as its
                // deallocator. Copy before freeing so callers never receive
                // an allocator-owned pointer.
                let bytes = unsafe { std::slice::from_raw_parts(pointer, length) };
                Ok(bytes.to_vec())
            };

            self.free();
            result
        }

        fn free(&mut self) {
            if !self.0.pbData.is_null() {
                unsafe {
                    let _ = LocalFree(Some(HLOCAL(self.0.pbData.cast())));
                }
                self.0.pbData = ptr::null_mut();
                self.0.cbData = 0;
            }
        }
    }

    impl Drop for LocalBlob {
        fn drop(&mut self) {
            self.free();
        }
    }

    pub(super) fn protect(payload: &[u8]) -> Result<Vec<u8>, String> {
        let length: u32 = payload
            .len()
            .try_into()
            .map_err(|_| "DPAPI protect failed: payload is too large".to_owned())?;
        let input = CRYPT_INTEGER_BLOB {
            cbData: length,
            pbData: payload.as_ptr() as *mut u8,
        };
        let mut output = LocalBlob::new();

        unsafe {
            CryptProtectData(
                &input,
                PCWSTR::null(),
                None,
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output.0,
            )
        }
        .map_err(|error| format!("DPAPI protect failed: {error}"))?;

        output.into_vec("protect")
    }

    pub(super) fn unprotect(protected: &[u8]) -> Result<Vec<u8>, String> {
        let length: u32 = protected
            .len()
            .try_into()
            .map_err(|_| "DPAPI unprotect failed: payload is too large".to_owned())?;
        let input = CRYPT_INTEGER_BLOB {
            cbData: length,
            pbData: protected.as_ptr() as *mut u8,
        };
        let mut output = LocalBlob::new();

        unsafe { CryptUnprotectData(&input, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut output.0) }
            .map_err(|error| format!("DPAPI unprotect failed: {error}"))?;

        output.into_vec("unprotect")
    }
}

#[cfg(windows)]
fn protect_windows(payload: &[u8]) -> Result<Vec<u8>, String> {
    windows_impl::protect(payload)
}

#[cfg(windows)]
fn unprotect_windows(protected: &[u8]) -> Result<Vec<u8>, String> {
    windows_impl::unprotect(protected)
}

#[cfg(all(test, windows))]
mod tests {
    use super::{protect, unprotect};

    #[test]
    fn round_trip_preserves_opaque_bytes() {
        let payload = [0, 1, 2, 127, 128, 254, 255];
        let protected = protect(&payload).expect("DPAPI protect should succeed");

        assert_ne!(protected, payload);
        assert_eq!(unprotect(&protected).expect("DPAPI unprotect should succeed"), payload);
    }

    #[test]
    fn malformed_payload_is_rejected_without_exposing_contents() {
        let error = unprotect(b"not a DPAPI payload").expect_err("malformed payload must fail");

        assert!(error.contains("DPAPI unprotect failed"));
        assert!(!error.contains("not a DPAPI payload"));
    }
}
