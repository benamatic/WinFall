//! OS-neutral request facade for the native Windows shell.
//!
//! The facade turns shell state into arguments for `freefall-windows`.  It
//! does not capture the screen, resolve an application, inspect UIA, or
//! decide who receives a session.  Those responsibilities stay with the
//! existing client and core layers.

use std::fmt;

use freefall_client_core::privacy::TargetBinding;
use freefall_client_core::protocol::DEFAULT_BRAIN_URL;

pub use crate::shell::ShellMode;

/// What the client is allowed to capture for this invocation.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum CaptureTarget {
    /// Capture the primary screen through the existing client backend.
    #[default]
    Screen,
    /// Bind capture and background actions to one named application.
    PrivateApp(String),
}

/// A process-and-window identity selected for a private invocation.
///
/// The process id is not sufficient because Windows can reuse it. Callers
/// should construct this from one [`crate::win::ApplicationListing`] and pass
/// it to [`ShellRequest::plan_with_private_binding`] immediately before
/// starting the client. The Windows-only validation then checks both the
/// process creation time and the window owner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrivateAppBinding {
    /// The app name used to select the process.
    pub application: String,
    /// Process id plus its creation time.
    pub target: TargetBinding,
    /// Window handle from the selected application identity.
    pub window_handle: isize,
}

/// Input supplied by the native shell to create one client invocation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellRequest {
    /// WebSocket URL of the brain endpoint.
    pub brain_url: String,
    /// User task sent to the existing client CLI.
    pub text: String,
    /// Safe by default: [`ShellMode::DryRun`].
    pub mode: ShellMode,
    /// Screen-wide or app-bound capture.
    pub capture: CaptureTarget,
    /// Maximum task duration in seconds.
    pub seconds: u64,
    /// Explicit acceptance of the recipients shown by the shell.
    pub privacy_accepted: bool,
}

impl Default for ShellRequest {
    fn default() -> Self {
        Self {
            brain_url: DEFAULT_BRAIN_URL.to_string(),
            text: String::new(),
            mode: ShellMode::DryRun,
            capture: CaptureTarget::Screen,
            seconds: 30,
            privacy_accepted: false,
        }
    }
}

/// A validated argument vector for the existing `freefall-windows` binary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientInvocationPlan {
    args: Vec<String>,
}

impl ClientInvocationPlan {
    /// Borrow the arguments in executable order.
    pub fn args(&self) -> &[String] {
        &self.args
    }

    /// Consume the plan and return arguments suitable for process creation.
    pub fn into_args(self) -> Vec<String> {
        self.args
    }
}

impl AsRef<[String]> for ClientInvocationPlan {
    fn as_ref(&self) -> &[String] {
        self.args()
    }
}

/// Why a shell request cannot become a client invocation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FacadeError {
    BrainUrlEmpty,
    TaskTextEmpty,
    PrivateAppEmpty,
    SecondsMustBePositive,
    DriveModeUnavailable,
    BackgroundRequiresPrivateApp,
    PrivacyNotAccepted,
    PrivateAppBindingRequired,
    PrivateAppBindingUnexpected,
    PrivateAppBindingAppMismatch,
    PrivateAppTargetInvalid(String),
    PrivateAppTargetUnavailable,
}

impl fmt::Display for FacadeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self {
            Self::BrainUrlEmpty => "brain URL must not be empty",
            Self::TaskTextEmpty => "task text must not be empty",
            Self::PrivateAppEmpty => "private capture requires a non-empty app name",
            Self::SecondsMustBePositive => "seconds must be greater than zero",
            Self::DriveModeUnavailable => "drive mode is unavailable to the native shell",
            Self::BackgroundRequiresPrivateApp => "background mode requires private capture for a named app",
            Self::PrivacyNotAccepted => "privacy acceptance is required before starting the client",
            Self::PrivateAppBindingRequired => "private capture requires a process and window binding",
            Self::PrivateAppBindingUnexpected => "a private app binding was supplied for screen capture",
            Self::PrivateAppBindingAppMismatch => "private app binding does not match the requested application",
            Self::PrivateAppTargetInvalid(reason) => return write!(f, "private app target rejected: {reason}"),
            Self::PrivateAppTargetUnavailable => "private app target validation is available on Windows only",
        };
        f.write_str(message)
    }
}

impl std::error::Error for FacadeError {}

impl ShellRequest {
    /// Validate the shell request and create arguments for `freefall-windows`.
    pub fn plan(&self) -> Result<ClientInvocationPlan, FacadeError> {
        self.plan_inner(None, false, false)
    }

    /// Validate a request using a process-and-window binding selected by the
    /// Windows discovery APIs. Private capture is rejected unless the binding
    /// is present, matches the requested app name, and is still valid at this
    /// point in time. The existing [`Self::plan`] API remains available for
    /// compatibility with callers that only build an argument vector.
    pub fn plan_with_private_binding(
        &self,
        binding: Option<PrivateAppBinding>,
    ) -> Result<ClientInvocationPlan, FacadeError> {
        self.plan_inner(binding, true, false)
    }

    /// A private Drive session is available only after the shell has gathered
    /// explicit mode consent and resolved the target identity.
    pub fn plan_with_private_drive_consent(&self, binding: PrivateAppBinding) -> Result<ClientInvocationPlan, FacadeError> {
        self.plan_inner(Some(binding), true, true)
    }

    fn plan_inner(
        &self,
        binding: Option<PrivateAppBinding>,
        require_private_binding: bool,
        private_drive_consent: bool,
    ) -> Result<ClientInvocationPlan, FacadeError> {
        if self.brain_url.trim().is_empty() {
            return Err(FacadeError::BrainUrlEmpty);
        }
        if self.text.trim().is_empty() {
            return Err(FacadeError::TaskTextEmpty);
        }
        if self.seconds == 0 {
            return Err(FacadeError::SecondsMustBePositive);
        }

        let private_app = match &self.capture {
            CaptureTarget::Screen => None,
            CaptureTarget::PrivateApp(app) if app.trim().is_empty() => {
                return Err(FacadeError::PrivateAppEmpty);
            }
            CaptureTarget::PrivateApp(app) => Some(app),
        };

        match (private_app, binding) {
            (None, Some(_)) => return Err(FacadeError::PrivateAppBindingUnexpected),
            (Some(_), None) if require_private_binding => return Err(FacadeError::PrivateAppBindingRequired),
            (Some(app), Some(binding)) => {
                if !app.trim().eq_ignore_ascii_case(binding.application.trim()) {
                    return Err(FacadeError::PrivateAppBindingAppMismatch);
                }
                validate_private_binding(binding)?;
            }
            (None, None) | (Some(_), None) => {}
        }

        if self.mode == ShellMode::Drive && (!private_drive_consent || private_app.is_none()) {
            return Err(FacadeError::DriveModeUnavailable);
        }
        if self.mode == ShellMode::Background && private_app.is_none() {
            return Err(FacadeError::BackgroundRequiresPrivateApp);
        }
        if !self.privacy_accepted {
            return Err(FacadeError::PrivacyNotAccepted);
        }

        let mut args = vec!["--brain".to_string(), self.brain_url.clone()];
        if self.mode == ShellMode::Drive {
            args.extend(["--session".to_string(), "--private-drive-consent".to_string()]);
        } else {
            args.extend(["--text".to_string(), self.text.clone()]);
        }
        args.extend(["--mode".to_string(), self.mode.as_protocol().as_str().to_string()]);
        if let Some(app) = private_app {
            args.extend(["--private".to_string(), app.clone()]);
        }
        args.extend(["--seconds".to_string(), self.seconds.to_string(), "--yes".to_string()]);

        Ok(ClientInvocationPlan { args })
    }
}

#[cfg(windows)]
fn validate_private_binding(binding: PrivateAppBinding) -> Result<(), FacadeError> {
    crate::win::revalidate_target(binding.target, binding.window_handle).map_err(FacadeError::PrivateAppTargetInvalid)
}

#[cfg(not(windows))]
fn validate_private_binding(_: PrivateAppBinding) -> Result<(), FacadeError> {
    Err(FacadeError::PrivateAppTargetUnavailable)
}

/// Build a validated invocation plan for the native shell.
pub fn build_plan(request: &ShellRequest) -> Result<ClientInvocationPlan, FacadeError> {
    request.plan()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn accepted_request() -> ShellRequest {
        ShellRequest {
            brain_url: "ws://127.0.0.1:8765/v1/session".into(),
            text: "open notepad".into(),
            mode: ShellMode::DryRun,
            capture: CaptureTarget::Screen,
            seconds: 12,
            privacy_accepted: true,
        }
    }

    #[test]
    fn defaults_are_dry_run_screen_and_unaccepted() {
        let request = ShellRequest::default();

        assert_eq!(request.mode, ShellMode::DryRun);
        assert_eq!(request.capture, CaptureTarget::Screen);
        assert!(!request.privacy_accepted);
    }

    #[test]
    fn screen_request_generates_cli_arguments() {
        let request = accepted_request();

        assert_eq!(
            request.plan().unwrap().args(),
            [
                "--brain",
                "ws://127.0.0.1:8765/v1/session",
                "--text",
                "open notepad",
                "--mode",
                "dry-run",
                "--seconds",
                "12",
                "--yes",
            ]
        );
    }

    #[test]
    fn private_background_request_includes_the_app() {
        let mut request = accepted_request();
        request.mode = ShellMode::Background;
        request.capture = CaptureTarget::PrivateApp("notepad".into());

        assert_eq!(
            request.plan().unwrap().args(),
            [
                "--brain",
                "ws://127.0.0.1:8765/v1/session",
                "--text",
                "open notepad",
                "--mode",
                "background",
                "--private",
                "notepad",
                "--seconds",
                "12",
                "--yes",
            ]
        );
    }

    #[test]
    fn validation_enforces_shell_safety_and_privacy() {
        let mut request = accepted_request();

        request.privacy_accepted = false;
        assert_eq!(request.plan(), Err(FacadeError::PrivacyNotAccepted));

        request.privacy_accepted = true;
        request.mode = ShellMode::Drive;
        assert_eq!(request.plan(), Err(FacadeError::DriveModeUnavailable));

        request.mode = ShellMode::Background;
        request.capture = CaptureTarget::Screen;
        assert_eq!(request.plan(), Err(FacadeError::BackgroundRequiresPrivateApp));
    }

    #[test]
    fn validation_rejects_blank_request_fields() {
        let mut request = accepted_request();

        request.brain_url = "  ".into();
        assert_eq!(request.plan(), Err(FacadeError::BrainUrlEmpty));

        request.brain_url = "ws://brain".into();
        request.text = "\n".into();
        assert_eq!(request.plan(), Err(FacadeError::TaskTextEmpty));

        request.text = "task".into();
        request.capture = CaptureTarget::PrivateApp(" ".into());
        assert_eq!(request.plan(), Err(FacadeError::PrivateAppEmpty));
    }

    #[test]
    fn strict_private_planning_requires_a_binding() {
        let mut request = accepted_request();
        request.capture = CaptureTarget::PrivateApp("notepad".into());

        assert_eq!(
            request.plan_with_private_binding(None),
            Err(FacadeError::PrivateAppBindingRequired)
        );
    }

    #[test]
    fn strict_private_planning_rejects_a_binding_for_another_app() {
        let mut request = accepted_request();
        request.capture = CaptureTarget::PrivateApp("notepad".into());
        let binding = PrivateAppBinding {
            application: "calculator".into(),
            target: TargetBinding {
                pid: 42,
                start_time: 100,
            },
            window_handle: 7,
        };

        assert_eq!(
            request.plan_with_private_binding(Some(binding)),
            Err(FacadeError::PrivateAppBindingAppMismatch)
        );
    }

    #[test]
    fn strict_private_planning_rejects_a_binding_for_screen_capture() {
        let request = accepted_request();
        let binding = PrivateAppBinding {
            application: "notepad".into(),
            target: TargetBinding {
                pid: 42,
                start_time: 100,
            },
            window_handle: 7,
        };

        assert_eq!(
            request.plan_with_private_binding(Some(binding)),
            Err(FacadeError::PrivateAppBindingUnexpected)
        );
    }

    #[cfg(windows)]
    #[test]
    fn strict_private_planning_rejects_a_binding_without_a_window() {
        let mut request = accepted_request();
        request.capture = CaptureTarget::PrivateApp("notepad".into());
        let binding = PrivateAppBinding {
            application: "NOTEPAD".into(),
            target: TargetBinding {
                pid: 42,
                start_time: 100,
            },
            window_handle: 0,
        };

        assert_eq!(
            request.plan_with_private_binding(Some(binding)),
            Err(FacadeError::PrivateAppTargetInvalid(
                "target window is unavailable".into()
            ))
        );
    }

    #[cfg(not(windows))]
    #[test]
    fn strict_private_planning_fails_closed_off_windows() {
        let mut request = accepted_request();
        request.capture = CaptureTarget::PrivateApp("notepad".into());
        let binding = PrivateAppBinding {
            application: "NOTEPAD".into(),
            target: TargetBinding {
                pid: 42,
                start_time: 100,
            },
            window_handle: 7,
        };

        assert_eq!(
            request.plan_with_private_binding(Some(binding)),
            Err(FacadeError::PrivateAppTargetUnavailable)
        );
    }
}
