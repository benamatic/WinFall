//! Local speech capability detection and provider boundary.
//!
//! This module deliberately stops at capability detection.  It probes the
//! Windows SAPI recognizer category locally, but it does not open a
//! microphone, capture samples, call a cloud service, or persist credentials.
//! The provider trait is the bounded seam for a future consented local
//! transcription implementation.

/// Stable identifier for the provider represented by this module.
pub const LOCAL_PROVIDER_ID: &str = "windows-sapi";

/// Why local transcription is or is not available.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TranscriptionSupport {
    /// No local Windows recognizer was found, or the platform is unsupported.
    Unavailable,
    /// A recognizer exists, but the safe capture/recognition adapter is not
    /// enabled yet. This state is intentionally not advertised as usable STT.
    CapabilityProbeOnly,
    /// A future provider may use this only after it has a tested local
    /// recognition implementation and consented audio lifecycle.
    Available,
}

/// The result of probing the local speech stack.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpeechCapabilities {
    /// Provider identifier suitable for UI diagnostics.
    pub provider: &'static str,
    /// Number of SAPI recognizer tokens visible to the current user.
    pub recognizer_count: usize,
    /// Whether a local recognizer was found.  This is not a promise that a
    /// microphone is present or that transcription has been implemented.
    pub recognizer_available: bool,
    /// Always false until a bounded, consented local transcription adapter is
    /// implemented and tested.
    pub transcription_available: bool,
}

impl SpeechCapabilities {
    /// Return an explicit state instead of making callers interpret the
    /// legacy boolean field.
    pub fn transcription_support(&self) -> TranscriptionSupport {
        if self.recognizer_available && self.transcription_available {
            TranscriptionSupport::Available
        } else if self.recognizer_available {
            TranscriptionSupport::CapabilityProbeOnly
        } else {
            TranscriptionSupport::Unavailable
        }
    }
}

/// Errors that prevent a capability probe from completing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpeechProbeError {
    /// This client only provides a Windows-local speech probe.
    UnsupportedPlatform,
    /// A local Windows API returned an error.  The message contains no audio
    /// samples, credentials, or network response data.
    Native(String),
}

impl std::fmt::Display for SpeechProbeError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnsupportedPlatform => formatter.write_str("local Windows speech is unavailable on this platform"),
            Self::Native(message) => formatter.write_str(message),
        }
    }
}

impl std::error::Error for SpeechProbeError {}

/// Errors returned by the future local transcription boundary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TranscriptionError {
    /// The local provider was not available at probe time.
    ProviderUnavailable,
    /// SAPI detection exists, but transcription is intentionally not enabled
    /// until its consent, lifecycle, and data-handling path are implemented.
    NotImplemented,
    /// The caller supplied no bounded PCM stream to the local boundary.
    InvalidAudio,
}

/// A provider boundary for strictly local transcription.
pub trait LocalTranscriptionProvider {
    /// Return the capabilities discovered when this provider was created.
    fn capabilities(&self) -> &SpeechCapabilities;

    /// Transcribe in-memory PCM samples using a local implementation.
    ///
    /// Implementations must not send samples or credentials over the network.
    /// The current provider returns [`TranscriptionError::NotImplemented`].
    fn transcribe(&mut self, samples: &[i16], sample_rate_hz: u32) -> Result<String, TranscriptionError>;
}

/// The Windows-local provider shell.  It is currently a probe-only adapter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalSpeechProvider {
    capabilities: SpeechCapabilities,
}

impl LocalSpeechProvider {
    /// Probe SAPI without opening an audio device or starting recognition.
    pub fn probe() -> Result<Self, SpeechProbeError> {
        probe_local().map(|capabilities| Self { capabilities })
    }
}

impl LocalTranscriptionProvider for LocalSpeechProvider {
    fn capabilities(&self) -> &SpeechCapabilities {
        &self.capabilities
    }

    fn transcribe(&mut self, samples: &[i16], sample_rate_hz: u32) -> Result<String, TranscriptionError> {
        if samples.is_empty() || !(8_000..=48_000).contains(&sample_rate_hz) {
            return Err(TranscriptionError::InvalidAudio);
        }
        if !self.capabilities.recognizer_available {
            return Err(TranscriptionError::ProviderUnavailable);
        }
        // SAPI probing is deliberately separate from recognition. Until the
        // consented audio-client and recognition lifecycle are implemented,
        // never imply that samples were transcribed.
        Err(TranscriptionError::NotImplemented)
    }
}

/// Probe the local speech stack without capturing or transmitting audio.
pub fn probe_local() -> Result<SpeechCapabilities, SpeechProbeError> {
    #[cfg(windows)]
    {
        windows_impl::probe_local()
    }

    #[cfg(not(windows))]
    {
        Err(SpeechProbeError::UnsupportedPlatform)
    }
}

#[cfg(windows)]
mod windows_impl {
    use windows::Win32::Media::Speech::{ISpObjectTokenCategory, SPCAT_RECOGNIZERS, SpObjectTokenCategory};
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
    };
    use windows::core::PCWSTR;

    use super::{LOCAL_PROVIDER_ID, SpeechCapabilities, SpeechProbeError};

    struct ComApartment;

    impl ComApartment {
        fn initialize() -> Result<Self, SpeechProbeError> {
            let result = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            result
                .ok()
                .map(|()| Self)
                .map_err(|error| SpeechProbeError::Native(format!("SAPI COM initialization failed: {error}")))
        }
    }

    impl Drop for ComApartment {
        fn drop(&mut self) {
            unsafe { CoUninitialize() };
        }
    }

    pub(super) fn probe_local() -> Result<SpeechCapabilities, SpeechProbeError> {
        let _com = ComApartment::initialize()?;
        let category: ISpObjectTokenCategory = unsafe {
            CoCreateInstance(&SpObjectTokenCategory, None, CLSCTX_INPROC_SERVER)
        }
        .map_err(|error| SpeechProbeError::Native(format!("SAPI recognizer category creation failed: {error}")))?;

        unsafe { category.SetId(SPCAT_RECOGNIZERS, false) }
            .map_err(|error| SpeechProbeError::Native(format!("SAPI recognizer category lookup failed: {error}")))?;
        let tokens = unsafe { category.EnumTokens(PCWSTR::null(), PCWSTR::null()) }
            .map_err(|error| SpeechProbeError::Native(format!("SAPI recognizer enumeration failed: {error}")))?;
        let mut count = 0;
        unsafe { tokens.GetCount(&mut count) }
            .map_err(|error| SpeechProbeError::Native(format!("SAPI recognizer count failed: {error}")))?;

        Ok(SpeechCapabilities {
            provider: LOCAL_PROVIDER_ID,
            recognizer_count: count as usize,
            recognizer_available: count != 0,
            transcription_available: false,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{
        LocalSpeechProvider, LocalTranscriptionProvider, SpeechCapabilities, TranscriptionError, TranscriptionSupport,
    };

    #[cfg(not(windows))]
    use super::SpeechProbeError;

    #[cfg(not(windows))]
    #[test]
    fn non_windows_probe_is_explicitly_unsupported() {
        assert_eq!(super::probe_local(), Err(SpeechProbeError::UnsupportedPlatform));
        assert_eq!(LocalSpeechProvider::probe(), Err(SpeechProbeError::UnsupportedPlatform));
    }

    #[test]
    fn provider_boundary_never_transcribes_in_probe_only_pass() {
        #[cfg(not(windows))]
        let mut provider = LocalSpeechProvider {
            capabilities: super::SpeechCapabilities {
                provider: super::LOCAL_PROVIDER_ID,
                recognizer_count: 0,
                recognizer_available: false,
                transcription_available: false,
            },
        };

        #[cfg(windows)]
        let mut provider = match LocalSpeechProvider::probe() {
            Ok(provider) => provider,
            Err(_) => return,
        };

        assert!(!provider.capabilities().transcription_available);
        assert_eq!(
            provider.capabilities().transcription_support(),
            if provider.capabilities().recognizer_available {
                TranscriptionSupport::CapabilityProbeOnly
            } else {
                TranscriptionSupport::Unavailable
            }
        );
        assert_eq!(provider.transcribe(&[], 16_000), Err(TranscriptionError::InvalidAudio));
        assert_eq!(
            provider.transcribe(&[0, 1, -1], 16_000),
            if provider.capabilities().recognizer_available {
                Err(TranscriptionError::NotImplemented)
            } else {
                Err(TranscriptionError::ProviderUnavailable)
            }
        );
    }

    #[test]
    fn capability_probe_only_is_not_reported_as_transcription() {
        let capabilities = SpeechCapabilities {
            provider: super::LOCAL_PROVIDER_ID,
            recognizer_count: 1,
            recognizer_available: true,
            transcription_available: false,
        };
        assert_eq!(
            capabilities.transcription_support(),
            TranscriptionSupport::CapabilityProbeOnly
        );
    }
}
