//! FixtureApp for Windows: the end-to-end test's target. A borderless window
//! (no title bar, so its accessibility tree holds only these controls) with
//! a Name field, a Password field holding a known secret, and a button.
//! It prints `ready pid=N` once shown, `pressed name=TEXT` on every press of
//! the button, and exits by itself after two minutes.

#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(not(windows))]
fn main() {
    eprintln!("freefall-fixture is a Win32 app; it runs on Windows only");
    std::process::exit(2);
}

#[cfg(windows)]
fn main() {
    if let Err(e) = app::run() {
        eprintln!("fixture: {e}");
        std::process::exit(1);
    }
}

#[cfg(windows)]
mod app {
    use std::io::Write;

    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::Graphics::Gdi::{COLOR_WINDOW, HBRUSH};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
    use windows::Win32::UI::WindowsAndMessaging::{
        BN_CLICKED, BS_AUTOCHECKBOX, BS_PUSHBUTTON, CreateWindowExW, DefWindowProcW, DispatchMessageW, ES_AUTOHSCROLL, ES_PASSWORD,
        GetDlgItem, GetForegroundWindow, GetMessageW, GetWindowTextW, HMENU, HWND_TOPMOST, IDC_ARROW, KillTimer,
        LoadCursorW, MSG, PostQuitMessage, RegisterClassW, SW_SHOW, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOSIZE,
        SWP_SHOWWINDOW, SetTimer, SetWindowPos, ShowWindow, TranslateMessage, WINDOW_EX_STYLE, WINDOW_STYLE,
        WM_COMMAND, WM_DESTROY, WM_TIMER, WNDCLASSW, WS_BORDER, WS_CHILD, WS_EX_NOACTIVATE, WS_POPUP, WS_TABSTOP,
        WS_VISIBLE,
    };
    use windows::core::{PCWSTR, w};

    pub const NAME_ID: i32 = 1;
    pub const PASSWORD_ID: i32 = 2;
    pub const BUTTON_ID: i32 = 3;
    /// The fixture's secret: the test checks it never leaves the client.
    pub const SECRET: &str = "fixture-secret-7f3a";
    const LIFETIME_MS: u32 = 120_000;

    fn text(hwnd: HWND, id: i32) -> String {
        // SAFETY: a child of our own window; the buffer outlives the call.
        unsafe {
            let Ok(child) = GetDlgItem(Some(hwnd), id) else {
                return String::new();
            };
            let mut buf = [0u16; 512];
            let n = GetWindowTextW(child, &mut buf);
            String::from_utf16_lossy(&buf[..n.max(0) as usize])
        }
    }

    extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        match msg {
            WM_COMMAND
                if (wparam.0 & 0xFFFF) as i32 == BUTTON_ID && ((wparam.0 >> 16) & 0xFFFF) as u32 == BN_CLICKED =>
            {
                println!("pressed name={}", text(hwnd, NAME_ID));
                let _ = std::io::stdout().flush();
                LRESULT(0)
            }
            WM_TIMER => {
                // SAFETY: our own window and timer.
                unsafe {
                    let _ = KillTimer(Some(hwnd), 1);
                    PostQuitMessage(0);
                }
                LRESULT(0)
            }
            WM_DESTROY => {
                // SAFETY: ends this thread's message loop.
                unsafe { PostQuitMessage(0) };
                LRESULT(0)
            }
            // SAFETY: default handling for everything else.
            _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
        }
    }

    fn child(
        parent: HWND,
        class: PCWSTR,
        title: PCWSTR,
        style: u32,
        id: i32,
        rect: [i32; 4],
    ) -> windows::core::Result<HWND> {
        // SAFETY: a child window of our own top-level window.
        unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class,
                title,
                WS_CHILD | WS_VISIBLE | WINDOW_STYLE(style),
                rect[0],
                rect[1],
                rect[2],
                rect[3],
                Some(parent),
                Some(HMENU(id as isize as *mut _)),
                None,
                None,
            )
        }
    }

    pub fn run() -> windows::core::Result<()> {
        // The closed-app launcher test copies this GUI executable to a
        // unique App Paths name. It takes no command-line arguments and
        // defaults to a disposable nonactivating window on that test lane.
        let closed = std::env::current_exe().ok().and_then(|path| path.file_name()?.to_str().map(str::to_owned))
            .is_some_and(|name| name.starts_with("WinFallClosedFixture-"));
        let background = closed || std::env::args().any(|arg| arg == "--background-fixture");
        let position = std::env::args()
            .find_map(|arg| {
                let raw = arg.strip_prefix("--fixture-position=")?;
                let (x, y) = raw.split_once(',')?;
                Some((x.parse::<i32>().ok()?, y.parse::<i32>().ok()?))
            })
            .unwrap_or(if closed { (2180, 80) } else { (120, 120) });
        let drive_size = std::env::args().find_map(|arg| {
            let (width, height) = arg.strip_prefix("--fixture-drive-size=")?.split_once(',')?;
            let (width, height) = (width.parse::<i32>().ok()?, height.parse::<i32>().ok()?);
            (width >= 440 && height >= 200).then_some((width, height))
        });
        if drive_size.is_some() {
            // The isolated desktop acceptance must cover physical monitor pixels.
            let _ = freefall_windows::win::init();
        }
        let (width, height) = drive_size.unwrap_or((440, 200));
        // SAFETY: a plain Win32 window on this thread with its message loop.
        unsafe {
            let foreground = GetForegroundWindow();
            let instance = GetModuleHandleW(None)?;
            let class = w!("FreefallFixture");
            let wc = WNDCLASSW {
                lpfnWndProc: Some(wndproc),
                hInstance: instance.into(),
                lpszClassName: class,
                hCursor: LoadCursorW(None, IDC_ARROW)?,
                hbrBackground: HBRUSH((COLOR_WINDOW.0 + 1) as isize as *mut _),
                ..Default::default()
            };
            RegisterClassW(&wc);
            let hwnd = CreateWindowExW(
                if background {
                    WS_EX_NOACTIVATE
                } else {
                    WINDOW_EX_STYLE(0)
                },
                class,
                w!("Freefall Fixture"),
                if background {
                    WS_POPUP | WS_BORDER
                } else {
                    WS_POPUP | WS_BORDER | WS_VISIBLE
                },
                position.0,
                position.1,
                width,
                height,
                None,
                None,
                Some(instance.into()),
                None,
            )?;
            child(hwnd, w!("STATIC"), w!("Name"), 0, 100, [12, 16, 80, 20])?;
            let name = child(
                hwnd,
                w!("EDIT"),
                if background { w!("old fixture value") } else { w!("") },
                (WS_BORDER | WS_TABSTOP).0 | ES_AUTOHSCROLL as u32,
                NAME_ID,
                [100, 12, 300, 26],
            )?;
            child(hwnd, w!("STATIC"), w!("Password"), 0, 101, [12, 56, 80, 20])?;
            let secret: Vec<u16> = SECRET.encode_utf16().chain(Some(0)).collect();
            child(
                hwnd,
                w!("EDIT"),
                PCWSTR(secret.as_ptr()),
                (WS_BORDER | WS_TABSTOP).0 | (ES_PASSWORD | ES_AUTOHSCROLL) as u32,
                PASSWORD_ID,
                [100, 52, 300, 26],
            )?;
            child(
                hwnd,
                w!("BUTTON"),
                w!("Press me"),
                WS_TABSTOP.0 | BS_PUSHBUTTON as u32,
                BUTTON_ID,
                [100, 110, 140, 34],
            )?;
            if std::env::args().any(|arg| arg == "--toggle-fixture") {
                child(
                    hwnd,
                    w!("BUTTON"),
                    w!("Disposable checkbox"),
                    WS_TABSTOP.0 | BS_AUTOCHECKBOX as u32,
                    4,
                    [100, 154, 220, 28],
                )?;
            }
            if background {
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                // Only explicitly placed test fixtures need to be above
                // another app for the actual screen hit-test. Keep their
                // own no-activate style and never change global focus.
                if std::env::args().any(|arg| arg.starts_with("--fixture-position=")) {
                    SetWindowPos(
                        hwnd,
                        Some(HWND_TOPMOST),
                        position.0,
                        position.1,
                        0,
                        0,
                        SWP_NOACTIVATE | SWP_NOSIZE | SWP_SHOWWINDOW,
                    )?;
                }
                // Establish focus inside the disposable app's own thread,
                // with a no-activate window. Never call SetForegroundWindow.
                let _ = SetFocus(Some(name));
                if GetForegroundWindow() != foreground {
                    eprintln!("fixture refused: foreground changed");
                    return Ok(());
                }
            } else {
                let _ = ShowWindow(hwnd, SW_SHOW);
                if drive_size.is_some() {
                    SetWindowPos(hwnd, Some(HWND_TOPMOST), position.0, position.1, width, height, SWP_SHOWWINDOW)?;
                }
            }
            SetTimer(Some(hwnd), 1, LIFETIME_MS, None);
            println!("ready pid={}", std::process::id());
            let _ = std::io::stdout().flush();
            let mut msg = MSG::default();
            // 0 is WM_QUIT and -1 an error: both end the loop (never spin on -1).
            while freefall_windows::hooks::pumped(GetMessageW(&mut msg, None, 0, 0).0)
                == freefall_windows::hooks::Pumped::Message
            {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        Ok(())
    }
}
