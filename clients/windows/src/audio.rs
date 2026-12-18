//! Windows microphone-device discovery and bounded WASAPI capture.
//!
//! Device metadata is intentionally separate from capture. A caller first
//! enumerates devices and selects an exact identifier, then passes that
//! identifier through [`capture_selected_input_device`]. Capture re-enumerates
//! active `eCapture` endpoints immediately before opening the audio client, so
//! a stale or substituted endpoint cannot be used accidentally.

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

/// The maximum wall-clock duration accepted by a single microphone capture.
///
/// This is a hard API limit, not merely the default. A caller cannot request a
/// longer capture through [`CaptureLimits::new`].
pub const MAX_CAPTURE_DURATION: Duration = Duration::from_secs(30);

/// The maximum number of mono samples retained by a single capture.
///
/// At 16 bits per sample this bounds the returned sample buffer to under 6 MiB
/// even when a device reports a high sample rate.
pub const MAX_CAPTURE_SAMPLES: usize = 2_880_000;

/// Errors from constructing hard capture limits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureLimitsError {
    ZeroDuration,
    DurationTooLong,
    ZeroSamples,
    TooManySamples,
}

impl std::fmt::Display for CaptureLimitsError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::ZeroDuration => "audio capture duration must be greater than zero",
            Self::DurationTooLong => "audio capture duration exceeds the hard maximum",
            Self::ZeroSamples => "audio capture sample limit must be greater than zero",
            Self::TooManySamples => "audio capture sample limit exceeds the hard maximum",
        })
    }
}

impl std::error::Error for CaptureLimitsError {}

/// Hard limits for one microphone capture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CaptureLimits {
    max_duration: Duration,
    max_samples: usize,
}

impl CaptureLimits {
    /// Construct limits without allowing a caller to exceed module-wide caps.
    pub fn new(max_duration: Duration, max_samples: usize) -> Result<Self, CaptureLimitsError> {
        if max_duration.is_zero() {
            return Err(CaptureLimitsError::ZeroDuration);
        }
        if max_duration > MAX_CAPTURE_DURATION {
            return Err(CaptureLimitsError::DurationTooLong);
        }
        if max_samples == 0 {
            return Err(CaptureLimitsError::ZeroSamples);
        }
        if max_samples > MAX_CAPTURE_SAMPLES {
            return Err(CaptureLimitsError::TooManySamples);
        }
        Ok(Self {
            max_duration,
            max_samples,
        })
    }

    pub fn max_duration(self) -> Duration {
        self.max_duration
    }

    pub fn max_samples(self) -> usize {
        self.max_samples
    }
}

impl Default for CaptureLimits {
    fn default() -> Self {
        Self {
            max_duration: MAX_CAPTURE_DURATION,
            max_samples: MAX_CAPTURE_SAMPLES,
        }
    }
}

/// A clonable stop token for a synchronous capture call.
///
/// Capture does not put audio into a background or unbounded queue. A caller
/// may clone this token and call [`CaptureStop::request_stop`] from another
/// thread; the bounded capture loop checks it before opening the endpoint,
/// between packets, and while converting a packet.
#[derive(Clone, Debug, Default)]
pub struct CaptureStop {
    requested: Arc<AtomicBool>,
}

impl CaptureStop {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn request_stop(&self) {
        self.requested.store(true, Ordering::Release);
    }

    /// Alias for callers that describe the same lifecycle as cancellation.
    pub fn cancel(&self) {
        self.request_stop();
    }

    pub fn is_requested(&self) -> bool {
        self.requested.load(Ordering::Acquire)
    }
}

/// The finite mono PCM16 result of one bounded capture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapturedAudio {
    /// The exact endpoint identifier revalidated immediately before capture.
    pub device_id: String,
    /// The source device's shared-mode sample rate. No resampling is done by
    /// this low-level seam; the speech owner can resample this bounded buffer.
    pub sample_rate: u32,
    /// Interleaved audio converted to one finite signed 16-bit sample per
    /// source frame.
    pub samples: Vec<i16>,
}

/// Errors from opening or running a bounded microphone capture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AudioCaptureError {
    EmptyIdentifier,
    NotAvailable,
    DuplicateIdentifier,
    Cancelled,
    UnsupportedPlatform,
    UnsupportedFormat(String),
    InvalidPacket(String),
    Native(String),
}

impl std::fmt::Display for AudioCaptureError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyIdentifier => formatter.write_str("audio input device identifier is empty"),
            Self::NotAvailable => formatter.write_str("requested audio input device is not currently available"),
            Self::DuplicateIdentifier => {
                formatter.write_str("audio input device enumeration contained a duplicate identifier")
            }
            Self::Cancelled => formatter.write_str("audio capture was stopped or cancelled"),
            Self::UnsupportedPlatform => formatter.write_str("Windows audio capture is unavailable on this platform"),
            Self::UnsupportedFormat(error) => write!(formatter, "unsupported Windows audio format: {error}"),
            Self::InvalidPacket(error) => write!(formatter, "invalid Windows audio packet: {error}"),
            Self::Native(error) => write!(formatter, "Windows audio capture failed: {error}"),
        }
    }
}

impl std::error::Error for AudioCaptureError {}

/// A locally enumerated Windows audio input endpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputDevice {
    /// Windows' stable endpoint identifier for later explicit selection.
    pub id: String,
    /// The user-facing friendly name reported by the endpoint property store.
    pub name: String,
    /// Whether this endpoint is the current Windows console capture default.
    pub is_default: bool,
    /// Whether the endpoint was returned from the active capture collection.
    /// This is deliberately exposed so callers do not infer capture support
    /// from a friendly name or a stale persisted identifier.
    pub capture_available: bool,
}

/// A validated selection made from a fresh [`enumerate_input_devices`] result.
///
/// The selection carries only metadata. It does not hold an audio handle and
/// cannot start capture by itself; callers must re-enumerate and validate the
/// identifier again immediately before opening a device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectedInputDevice {
    pub id: String,
    pub name: String,
    pub is_default: bool,
}

/// Errors from selecting an input endpoint by its exact Windows identifier.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InputDeviceSelectionError {
    EmptyIdentifier,
    NotAvailable,
    DuplicateIdentifier,
}

impl std::fmt::Display for InputDeviceSelectionError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::EmptyIdentifier => "audio input device identifier is empty",
            Self::NotAvailable => "requested audio input device is not currently available",
            Self::DuplicateIdentifier => "audio input device enumeration contained a duplicate identifier",
        })
    }
}

impl std::error::Error for InputDeviceSelectionError {}

/// Validate an exact identifier against a fresh enumeration.
pub fn select_input_device(
    devices: &[InputDevice],
    requested_id: &str,
) -> Result<SelectedInputDevice, InputDeviceSelectionError> {
    let requested_id = requested_id.trim();
    if requested_id.is_empty() {
        return Err(InputDeviceSelectionError::EmptyIdentifier);
    }

    let mut match_device = None;
    for device in devices {
        if devices.iter().filter(|candidate| candidate.id == device.id).count() > 1 {
            return Err(InputDeviceSelectionError::DuplicateIdentifier);
        }
        if device.id == requested_id {
            match_device = Some(device);
        }
    }

    let device = match_device.ok_or(InputDeviceSelectionError::NotAvailable)?;
    if !device.capture_available {
        return Err(InputDeviceSelectionError::NotAvailable);
    }
    Ok(SelectedInputDevice {
        id: device.id.clone(),
        name: device.name.clone(),
        is_default: device.is_default,
    })
}

/// Enumerate active local microphone/input endpoints by name.
pub fn enumerate_input_devices() -> Result<Vec<InputDevice>, String> {
    #[cfg(windows)]
    {
        windows_impl::enumerate_input_devices()
    }

    #[cfg(not(windows))]
    {
        Err("Windows audio-device enumeration is unavailable on this platform".to_owned())
    }
}

/// Capture from an exact endpoint identifier after a fresh active `eCapture`
/// enumeration.
pub fn capture_input_device(
    requested_id: &str,
    limits: CaptureLimits,
    stop: &CaptureStop,
) -> Result<CapturedAudio, AudioCaptureError> {
    #[cfg(windows)]
    {
        windows_impl::capture_input_device(requested_id, limits, stop)
    }

    #[cfg(not(windows))]
    {
        let _ = (requested_id, limits, stop);
        Err(AudioCaptureError::UnsupportedPlatform)
    }
}

/// Capture from the Windows console's current default input endpoint.
///
/// The default is resolved at the moment capture begins, so changing the
/// Windows microphone in Settings is enough; the shell does not need to own a
/// second audio-routing preference. The endpoint is still revalidated by the
/// bounded capture implementation before it is opened.
pub fn capture_default_input_device(
    limits: CaptureLimits,
    stop: &CaptureStop,
) -> Result<CapturedAudio, AudioCaptureError> {
    #[cfg(windows)]
    {
        let devices = enumerate_input_devices().map_err(AudioCaptureError::Native)?;
        let device = devices
            .iter()
            .find(|device| device.is_default && device.capture_available)
            .or_else(|| devices.iter().find(|device| device.capture_available))
            .ok_or(AudioCaptureError::NotAvailable)?;
        capture_input_device(&device.id, limits, stop)
    }

    #[cfg(not(windows))]
    {
        let _ = (limits, stop);
        Err(AudioCaptureError::UnsupportedPlatform)
    }
}

/// Capture from a metadata selection produced by [`select_input_device`].
///
/// The selection is only a user-facing snapshot. The implementation still
/// re-enumerates active capture endpoints and validates its exact identifier
/// immediately before opening WASAPI.
pub fn capture_selected_input_device(
    selected: &SelectedInputDevice,
    limits: CaptureLimits,
    stop: &CaptureStop,
) -> Result<CapturedAudio, AudioCaptureError> {
    capture_input_device(&selected.id, limits, stop)
}

#[cfg(any(windows, test))]
fn normalize_name(name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        Err("audio input device has no friendly name".to_owned())
    } else {
        Ok(name.to_owned())
    }
}

#[cfg(windows)]
mod windows_impl {
    use std::ffi::c_void;
    use std::ptr;
    use std::thread;
    use std::time::Instant;

    use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
    use windows::Win32::Media::Audio::{
        AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, DEVICE_STATE_ACTIVE, IAudioCaptureClient, IAudioClient,
        IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, WAVEFORMATEX, WAVEFORMATEXTENSIBLE, eCapture,
    };
    use windows::Win32::System::Com::StructuredStorage::{PROPVARIANT, PropVariantClear};
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize,
        STGM_READ,
    };
    use windows::Win32::System::Variant::VT_LPWSTR;
    use windows::core::{GUID, PWSTR};

    use super::{AudioCaptureError, CaptureLimits, CaptureStop, CapturedAudio, InputDevice, normalize_name};

    const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;
    const WAVE_FORMAT_EXTENSIBLE: u16 = 0xfffe;
    const WAVE_FORMAT_PCM: u16 = 1;
    const WAVE_FORMAT_EXTENSIBLE_SIZE: usize = 22;
    const KSDATAFORMAT_SUBTYPE_PCM: GUID = GUID::from_u128(0x00000001_0000_0010_8000_00aa00389b71);
    const KSDATAFORMAT_SUBTYPE_IEEE_FLOAT: GUID = GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);
    const CAPTURE_POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(5);
    const SHARED_BUFFER_DURATION_HNS: i64 = 1_000_000;

    struct ComApartment;

    impl ComApartment {
        fn initialize() -> Result<Self, String> {
            let result = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            result
                .ok()
                .map(|()| Self)
                .map_err(|error| format!("audio COM initialization failed: {error}"))
        }
    }

    impl Drop for ComApartment {
        fn drop(&mut self) {
            unsafe { CoUninitialize() };
        }
    }

    struct CoTaskString(PWSTR);

    impl Drop for CoTaskString {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { CoTaskMemFree(Some(self.0.as_ptr().cast::<c_void>())) };
            }
        }
    }

    fn take_device_id(id: PWSTR, index: u32) -> Result<String, String> {
        let id = CoTaskString(id);
        if id.0.is_null() {
            return Err(format!("audio input device {index} returned a null identifier"));
        }
        let value = unsafe { String::from_utf16_lossy(id.0.as_wide()) };
        if value.is_empty() {
            Err(format!("audio input device {index} returned an empty identifier"))
        } else {
            Ok(value)
        }
    }

    struct PropertyValue(PROPVARIANT);

    impl Drop for PropertyValue {
        fn drop(&mut self) {
            unsafe {
                let _ = PropVariantClear(&mut self.0);
            }
        }
    }

    fn friendly_name(device: &IMMDevice, index: u32) -> Result<String, String> {
        let store = unsafe { device.OpenPropertyStore(STGM_READ) }
            .map_err(|error| format!("audio input device {index} property store failed: {error}"))?;
        let value = unsafe { store.GetValue(&PKEY_Device_FriendlyName) }
            .map_err(|error| format!("audio input device {index} friendly-name lookup failed: {error}"))?;
        let value = PropertyValue(value);
        let property = unsafe { &value.0.Anonymous.Anonymous };
        if property.vt != VT_LPWSTR {
            return Err(format!(
                "audio input device {index} friendly name has an unexpected type"
            ));
        }
        let name = unsafe { property.Anonymous.pwszVal };
        if name.is_null() {
            return Err(format!("audio input device {index} has a null friendly name"));
        }
        let name = unsafe { String::from_utf16_lossy(name.as_wide()) };
        normalize_name(&name).map_err(|error| format!("audio input device {index}: {error}"))
    }

    pub(super) fn enumerate_input_devices() -> Result<Vec<InputDevice>, String> {
        let _com = ComApartment::initialize()?;
        let enumerator: IMMDeviceEnumerator =
            unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_INPROC_SERVER) }
                .map_err(|error| format!("audio device enumerator creation failed: {error}"))?;
        let default_id =
            unsafe { enumerator.GetDefaultAudioEndpoint(eCapture, windows::Win32::Media::Audio::eConsole) }
                .ok()
                .and_then(|device| unsafe { device.GetId().ok() })
                .and_then(|id| {
                    let id = CoTaskString(id);
                    (!id.0.is_null()).then(|| unsafe { String::from_utf16_lossy(id.0.as_wide()) })
                });
        let collection = unsafe { enumerator.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE) }
            .map_err(|error| format!("audio input-device enumeration failed: {error}"))?;
        let count =
            unsafe { collection.GetCount() }.map_err(|error| format!("audio input-device count failed: {error}"))?;
        let mut devices = Vec::with_capacity(count as usize);

        for index in 0..count {
            let device = unsafe { collection.Item(index) }
                .map_err(|error| format!("audio input device {index} lookup failed: {error}"))?;
            let id = unsafe { device.GetId() }
                .map_err(|error| format!("audio input device {index} identifier lookup failed: {error}"))?;
            devices.push(InputDevice {
                id: take_device_id(id, index)?,
                name: friendly_name(&device, index)?,
                is_default: false,
                capture_available: true,
            });
        }

        if let Some(default_id) = default_id {
            for device in &mut devices {
                device.is_default = device.id == default_id;
            }
        }

        devices.sort_by(|left, right| {
            left.name
                .to_ascii_lowercase()
                .cmp(&right.name.to_ascii_lowercase())
                .then_with(|| left.id.cmp(&right.id))
        });
        Ok(devices)
    }

    pub(super) fn capture_input_device(
        requested_id: &str,
        limits: CaptureLimits,
        stop: &CaptureStop,
    ) -> Result<CapturedAudio, AudioCaptureError> {
        let requested_id = requested_id.trim();
        if requested_id.is_empty() {
            return Err(AudioCaptureError::EmptyIdentifier);
        }
        if stop.is_requested() {
            return Err(AudioCaptureError::Cancelled);
        }

        let _com = ComApartment::initialize().map_err(AudioCaptureError::Native)?;
        let enumerator: IMMDeviceEnumerator =
            unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_INPROC_SERVER) }
                .map_err(|error| native_error("audio device enumerator creation", error))?;
        let (endpoint, endpoint_id) = exact_active_capture_endpoint(&enumerator, requested_id)?;
        if stop.is_requested() {
            return Err(AudioCaptureError::Cancelled);
        }

        let client: IAudioClient = unsafe { endpoint.Activate(CLSCTX_INPROC_SERVER, None) }
            .map_err(|error| native_error("audio client activation", error))?;
        let format_pointer =
            unsafe { client.GetMixFormat() }.map_err(|error| native_error("audio mix-format lookup", error))?;
        let format_pointer = CoTaskMemFormat(format_pointer);
        let format = inspect_format(format_pointer.0)?;
        let max_frames = max_capture_frames(limits, format.sample_rate)?;

        unsafe {
            client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                0,
                SHARED_BUFFER_DURATION_HNS,
                0,
                format_pointer.0,
                None,
            )
        }
        .map_err(|error| native_error("shared capture initialization", error))?;

        let buffer_frames =
            unsafe { client.GetBufferSize() }.map_err(|error| native_error("capture-buffer size lookup", error))?;
        if buffer_frames == 0 {
            return Err(AudioCaptureError::InvalidPacket(
                "WASAPI returned a zero-frame capture buffer".to_owned(),
            ));
        }
        let capture_client: IAudioCaptureClient =
            unsafe { client.GetService() }.map_err(|error| native_error("capture-client service lookup", error))?;
        let mut running_client = AudioClientGuard::new(client);
        running_client.start()?;

        let started_at = Instant::now();
        let mut samples = Vec::with_capacity(max_frames);
        while samples.len() < max_frames {
            if stop.is_requested() {
                return Err(AudioCaptureError::Cancelled);
            }
            if started_at.elapsed() >= limits.max_duration() {
                break;
            }

            let packet_frames = unsafe { capture_client.GetNextPacketSize() }
                .map_err(|error| native_error("next capture-packet size lookup", error))?;
            if packet_frames == 0 {
                thread::sleep(CAPTURE_POLL_INTERVAL);
                continue;
            }
            if packet_frames > buffer_frames {
                return Err(AudioCaptureError::InvalidPacket(format!(
                    "WASAPI packet has {packet_frames} frames, larger than buffer {buffer_frames}"
                )));
            }

            let mut data = ptr::null_mut();
            let mut frames = 0u32;
            let mut flags = 0u32;
            unsafe { capture_client.GetBuffer(&mut data, &mut frames, &mut flags, None, None) }
                .map_err(|error| native_error("capture-packet access", error))?;

            let remaining = max_frames - samples.len();
            let frames_to_convert = usize::try_from(frames)
                .map(|frames| frames.min(remaining))
                .map_err(|_| AudioCaptureError::InvalidPacket("capture packet frame count overflowed".to_owned()))?;
            let conversion = if flags & (AUDCLNT_BUFFERFLAGS_SILENT.0 as u32) != 0 {
                append_silence(&mut samples, frames_to_convert, stop)
            } else {
                convert_packet(data, frames_to_convert, &format, &mut samples, stop)
            };
            let release = unsafe { capture_client.ReleaseBuffer(frames) };
            if let Err(error) = release {
                return Err(native_error("capture-packet release", error));
            }
            conversion?;

            if frames_to_convert < usize::try_from(frames).unwrap_or(usize::MAX) {
                break;
            }
        }

        Ok(CapturedAudio {
            device_id: endpoint_id,
            sample_rate: format.sample_rate,
            samples,
        })
    }

    fn exact_active_capture_endpoint(
        enumerator: &IMMDeviceEnumerator,
        requested_id: &str,
    ) -> Result<(IMMDevice, String), AudioCaptureError> {
        let collection = unsafe { enumerator.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE) }
            .map_err(|error| native_error("audio input-device enumeration", error))?;
        let count =
            unsafe { collection.GetCount() }.map_err(|error| native_error("audio input-device count lookup", error))?;
        let mut seen = Vec::with_capacity(count as usize);
        let mut matched = None;

        for index in 0..count {
            let device =
                unsafe { collection.Item(index) }.map_err(|error| native_error("audio input-device lookup", error))?;
            let id = unsafe { device.GetId() }
                .map_err(|error| native_error("audio input-device identifier lookup", error))?;
            let id = take_device_id(id, index).map_err(AudioCaptureError::Native)?;
            if seen.iter().any(|seen_id| seen_id == &id) {
                return Err(AudioCaptureError::DuplicateIdentifier);
            }
            seen.push(id.clone());
            if id == requested_id {
                matched = Some((device, id));
            }
        }

        let (device, endpoint_id) = matched.ok_or(AudioCaptureError::NotAvailable)?;
        let state =
            unsafe { device.GetState() }.map_err(|error| native_error("audio input-device state lookup", error))?;
        if state != DEVICE_STATE_ACTIVE {
            return Err(AudioCaptureError::NotAvailable);
        }
        Ok((device, endpoint_id))
    }

    fn native_error(operation: &str, error: impl std::fmt::Display) -> AudioCaptureError {
        AudioCaptureError::Native(format!("{operation}: {error}"))
    }

    struct CoTaskMemFormat(*mut WAVEFORMATEX);

    impl Drop for CoTaskMemFormat {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { CoTaskMemFree(Some(self.0.cast::<c_void>())) };
            }
        }
    }

    struct AudioClientGuard {
        client: IAudioClient,
        started: bool,
    }

    impl AudioClientGuard {
        fn new(client: IAudioClient) -> Self {
            Self { client, started: false }
        }

        fn start(&mut self) -> Result<(), AudioCaptureError> {
            unsafe { self.client.Start() }.map_err(|error| native_error("capture-client start", error))?;
            self.started = true;
            Ok(())
        }
    }

    impl Drop for AudioClientGuard {
        fn drop(&mut self) {
            if self.started {
                let _ = unsafe { self.client.Stop() };
            }
        }
    }

    #[derive(Clone, Copy)]
    enum SampleKind {
        Pcm,
        Float,
    }

    #[derive(Clone, Copy)]
    struct AudioFormat {
        sample_rate: u32,
        channels: usize,
        block_align: usize,
        bytes_per_sample: usize,
        container_bits: u16,
        valid_bits: u16,
        kind: SampleKind,
    }

    fn inspect_format(format: *const WAVEFORMATEX) -> Result<AudioFormat, AudioCaptureError> {
        if format.is_null() {
            return Err(AudioCaptureError::UnsupportedFormat(
                "WASAPI returned a null mix format".to_owned(),
            ));
        }
        let base = unsafe { ptr::read_unaligned(format) };
        let format_tag = base.wFormatTag;
        let channels = usize::from(base.nChannels);
        if channels == 0 {
            return Err(AudioCaptureError::UnsupportedFormat(
                "format has no channels".to_owned(),
            ));
        }
        if base.nSamplesPerSec == 0 {
            return Err(AudioCaptureError::UnsupportedFormat(
                "format has no sample rate".to_owned(),
            ));
        }

        let (kind, container_bits, valid_bits) = if format_tag == WAVE_FORMAT_EXTENSIBLE {
            if usize::from(base.cbSize) < WAVE_FORMAT_EXTENSIBLE_SIZE {
                return Err(AudioCaptureError::UnsupportedFormat(
                    "extensible format is shorter than WAVEFORMATEXTENSIBLE".to_owned(),
                ));
            }
            let extended = unsafe { ptr::read_unaligned(format.cast::<WAVEFORMATEXTENSIBLE>()) };
            let valid_bits = unsafe { extended.Samples.wValidBitsPerSample };
            let sub_format = unsafe { ptr::read_unaligned(ptr::addr_of!(extended.SubFormat)) };
            let kind = if sub_format == KSDATAFORMAT_SUBTYPE_PCM {
                SampleKind::Pcm
            } else if sub_format == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT {
                SampleKind::Float
            } else {
                return Err(AudioCaptureError::UnsupportedFormat(
                    "extensible format is neither PCM nor IEEE float".to_owned(),
                ));
            };
            (kind, base.wBitsPerSample, valid_bits)
        } else {
            let kind = if format_tag == WAVE_FORMAT_PCM {
                SampleKind::Pcm
            } else if format_tag == WAVE_FORMAT_IEEE_FLOAT {
                SampleKind::Float
            } else {
                return Err(AudioCaptureError::UnsupportedFormat(format!(
                    "unsupported format tag {}",
                    format_tag
                )));
            };
            (kind, base.wBitsPerSample, base.wBitsPerSample)
        };

        if container_bits == 0 || valid_bits == 0 || valid_bits > container_bits {
            return Err(AudioCaptureError::UnsupportedFormat(
                "format has invalid sample-width fields".to_owned(),
            ));
        }
        let block_align = usize::from(base.nBlockAlign);
        let bytes_per_sample = block_align.checked_div(channels).ok_or_else(|| {
            AudioCaptureError::UnsupportedFormat("block alignment is smaller than channel count".to_owned())
        })?;
        let expected_bytes = usize::from(container_bits).div_ceil(8);
        if bytes_per_sample == 0 || bytes_per_sample != expected_bytes || block_align % channels != 0 {
            return Err(AudioCaptureError::UnsupportedFormat(
                "block alignment does not match the declared sample width".to_owned(),
            ));
        }
        match kind {
            SampleKind::Pcm if container_bits > 32 => {
                return Err(AudioCaptureError::UnsupportedFormat(
                    "PCM containers wider than 32 bits are not supported".to_owned(),
                ));
            }
            SampleKind::Float if !matches!(container_bits, 32 | 64) || valid_bits != container_bits => {
                return Err(AudioCaptureError::UnsupportedFormat(
                    "only 32-bit and 64-bit IEEE float are supported".to_owned(),
                ));
            }
            _ => {}
        }

        Ok(AudioFormat {
            sample_rate: base.nSamplesPerSec,
            channels,
            block_align,
            bytes_per_sample,
            container_bits,
            valid_bits,
            kind,
        })
    }

    fn max_capture_frames(limits: CaptureLimits, sample_rate: u32) -> Result<usize, AudioCaptureError> {
        let duration_frames = limits
            .max_duration()
            .as_nanos()
            .checked_mul(u128::from(sample_rate))
            .map(|frames| frames / 1_000_000_000)
            .and_then(|frames| usize::try_from(frames).ok())
            .ok_or_else(|| AudioCaptureError::InvalidPacket("capture frame limit overflowed".to_owned()))?;
        let max_frames = limits.max_samples().min(duration_frames);
        if max_frames == 0 {
            return Err(AudioCaptureError::InvalidPacket(
                "capture limits allow less than one source frame".to_owned(),
            ));
        }
        Ok(max_frames)
    }

    fn append_silence(samples: &mut Vec<i16>, frames: usize, stop: &CaptureStop) -> Result<(), AudioCaptureError> {
        for frame in 0..frames {
            if frame % 256 == 0 && stop.is_requested() {
                return Err(AudioCaptureError::Cancelled);
            }
            samples.push(0);
        }
        Ok(())
    }

    fn convert_packet(
        data: *const u8,
        frames: usize,
        format: &AudioFormat,
        samples: &mut Vec<i16>,
        stop: &CaptureStop,
    ) -> Result<(), AudioCaptureError> {
        let packet_bytes = frames
            .checked_mul(format.block_align)
            .ok_or_else(|| AudioCaptureError::InvalidPacket("capture packet byte count overflowed".to_owned()))?;
        if packet_bytes != 0 && data.is_null() {
            return Err(AudioCaptureError::InvalidPacket(
                "non-silent capture packet has a null data pointer".to_owned(),
            ));
        }

        for frame in 0..frames {
            if frame % 256 == 0 && stop.is_requested() {
                return Err(AudioCaptureError::Cancelled);
            }
            let frame_pointer = unsafe { data.add(frame * format.block_align) };
            let mut sum = 0.0f64;
            for channel in 0..format.channels {
                let sample_pointer = unsafe { frame_pointer.add(channel * format.bytes_per_sample) };
                let sample = unsafe { decode_sample(sample_pointer, format) };
                if sample.is_finite() {
                    sum += sample;
                }
            }
            samples.push(to_pcm16(sum / format.channels as f64));
        }
        Ok(())
    }

    unsafe fn decode_sample(pointer: *const u8, format: &AudioFormat) -> f64 {
        match format.kind {
            SampleKind::Pcm => {
                let raw = unsafe { read_little_endian(pointer, format.bytes_per_sample) };
                if format.bytes_per_sample == 1 && format.valid_bits == 8 {
                    return (raw as f64 - 128.0) / 128.0;
                }
                let mask = if format.valid_bits == 32 {
                    u64::from(u32::MAX)
                } else {
                    (1u64 << format.valid_bits) - 1
                };
                let raw = raw & mask;
                let sign_bit = 1u64 << (format.valid_bits - 1);
                let signed = if raw & sign_bit != 0 {
                    raw as i64 - (1i64 << format.valid_bits)
                } else {
                    raw as i64
                };
                signed as f64 / (1u64 << (format.valid_bits - 1)) as f64
            }
            SampleKind::Float => {
                let raw = unsafe { read_little_endian(pointer, format.bytes_per_sample) };
                let value = if format.container_bits == 32 {
                    f32::from_bits(raw as u32) as f64
                } else {
                    f64::from_bits(raw)
                };
                if value.is_finite() { value } else { 0.0 }
            }
        }
    }

    unsafe fn read_little_endian(pointer: *const u8, bytes: usize) -> u64 {
        let mut value = 0u64;
        for offset in 0..bytes {
            value |= unsafe { u64::from(ptr::read(pointer.add(offset))) } << (offset * 8);
        }
        value
    }

    fn to_pcm16(value: f64) -> i16 {
        if !value.is_finite() {
            return 0;
        }
        let value = value.clamp(-1.0, 1.0);
        if value <= -1.0 {
            -i16::MAX - 1
        } else if value >= 1.0 {
            i16::MAX
        } else {
            let scaled = if value < 0.0 { value * 32768.0 } else { value * 32767.0 };
            scaled.round() as i16
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{
        AudioCaptureError, CaptureLimits, CaptureLimitsError, CaptureStop, InputDevice, InputDeviceSelectionError,
        MAX_CAPTURE_DURATION, MAX_CAPTURE_SAMPLES, normalize_name, select_input_device,
    };

    #[test]
    fn blank_friendly_names_are_rejected() {
        assert_eq!(
            normalize_name(" \t\r\n"),
            Err("audio input device has no friendly name".to_owned())
        );
        assert_eq!(normalize_name(" Microphone "), Ok("Microphone".to_owned()));
    }

    fn device(id: &str, available: bool) -> InputDevice {
        InputDevice {
            id: id.to_owned(),
            name: format!("Microphone {id}"),
            is_default: id == "default",
            capture_available: available,
        }
    }

    #[test]
    fn selection_requires_an_exact_current_capture_endpoint() {
        let devices = vec![device("default", true), device("other", true)];
        let selected = select_input_device(&devices, "default").expect("fresh endpoint is selectable");
        assert_eq!(selected.id, "default");
        assert!(selected.is_default);
        assert_eq!(
            select_input_device(&devices, "missing"),
            Err(InputDeviceSelectionError::NotAvailable)
        );
        assert_eq!(
            select_input_device(&devices, " "),
            Err(InputDeviceSelectionError::EmptyIdentifier)
        );
    }

    #[test]
    fn selection_rejects_unavailable_or_ambiguous_metadata() {
        assert_eq!(
            select_input_device(&[device("gone", false)], "gone"),
            Err(InputDeviceSelectionError::NotAvailable)
        );
        assert_eq!(
            select_input_device(&[device("same", true), device("same", true)], "same"),
            Err(InputDeviceSelectionError::DuplicateIdentifier)
        );
    }

    #[test]
    fn capture_limits_are_hard_bounded() {
        assert_eq!(
            CaptureLimits::new(Duration::ZERO, 1),
            Err(CaptureLimitsError::ZeroDuration)
        );
        assert_eq!(
            CaptureLimits::new(MAX_CAPTURE_DURATION + Duration::from_nanos(1), 1),
            Err(CaptureLimitsError::DurationTooLong)
        );
        assert_eq!(
            CaptureLimits::new(Duration::from_secs(1), 0),
            Err(CaptureLimitsError::ZeroSamples)
        );
        assert_eq!(
            CaptureLimits::new(Duration::from_secs(1), MAX_CAPTURE_SAMPLES + 1),
            Err(CaptureLimitsError::TooManySamples)
        );
        let limits = CaptureLimits::default();
        assert_eq!(limits.max_duration(), MAX_CAPTURE_DURATION);
        assert_eq!(limits.max_samples(), MAX_CAPTURE_SAMPLES);
    }

    #[test]
    fn capture_stop_is_shared_and_idempotent() {
        let stop = CaptureStop::new();
        let clone = stop.clone();
        assert!(!stop.is_requested());
        clone.cancel();
        assert!(stop.is_requested());
        stop.request_stop();
        assert!(clone.is_requested());
    }

    #[cfg(windows)]
    #[test]
    fn an_already_stopped_capture_does_not_open_a_device() {
        let stop = CaptureStop::new();
        stop.request_stop();
        assert_eq!(
            super::capture_input_device("not-a-real-endpoint", CaptureLimits::default(), &stop),
            Err(AudioCaptureError::Cancelled)
        );
    }

    #[cfg(not(windows))]
    #[test]
    fn non_windows_reports_an_explicit_unsupported_result() {
        let error = super::enumerate_input_devices().expect_err("audio must be unsupported here");
        assert!(error.contains("unavailable on this platform"));
    }

    #[cfg(not(windows))]
    #[test]
    fn non_windows_capture_reports_an_explicit_unsupported_result() {
        let error = super::capture_input_device("endpoint", CaptureLimits::default(), &CaptureStop::new())
            .expect_err("audio capture must be unsupported here");
        assert_eq!(error, AudioCaptureError::UnsupportedPlatform);
    }

    #[cfg(windows)]
    #[test]
    fn windows_enumeration_returns_metadata_or_a_clear_native_error() {
        match super::enumerate_input_devices() {
            Ok(devices) => {
                for device in devices {
                    assert!(!device.id.is_empty());
                    assert!(!device.name.is_empty());
                }
            }
            Err(error) => assert!(error.starts_with("audio "), "unexpected audio error: {error}"),
        }
    }
}
