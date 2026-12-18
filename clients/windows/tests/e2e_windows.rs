//! End to end on a real Windows desktop (the windows-latest runner): the real
//! backends against the Win32 fixture app and the real brain with a scripted
//! fake model. Private mode, background mode: the client reads the fixture's
//! UI Automation tree, the scripted planner types into the Name field and
//! presses the button by element number, and the fixture reports the press.
//! Also: a full-screen frame, and the hooks seeing Esc twice.
//!
//! These inject input and capture the screen, so they only run when
//! FREEFALL_WINDOWS_E2E=1 (CI sets it); elsewhere they return at once. With
//! it set, the Private-mode test needs FREEFALL_PYTHON pointing at a Python
//! with the brain installed, and fails without it rather than skipping.
#![cfg(windows)]

use std::cell::RefCell;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::rc::Rc;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use freefall_client_core::backend::{Accessibility, AxAction, BackgroundText, Capture, Frame};
use freefall_client_core::privacy::{self, AxNode, CapturePlan, CaptureScope, TargetBinding, WindowInfo};
use freefall_client_core::protocol::{AxElement, BrainEvent, DisplayInfo, Mode};
use freefall_client_core::safety::{Decision, InputArbiter};
use freefall_client_core::transport::WsTransport;
use freefall_client_core::{Client, ClientConfig};
use freefall_windows::{CLIENT_NAME, win};

const SECRET: &str = "fixture-secret-7f3a";

fn enabled() -> bool {
    if std::env::var("FREEFALL_WINDOWS_E2E").as_deref() != Ok("1") {
        eprintln!("skipped: set FREEFALL_WINDOWS_E2E=1 on a Windows desktop you can give to the test");
        return false;
    }
    true
}

fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..").join("..")
}

struct Proc(Child);

impl Drop for Proc {
    fn drop(&mut self) {
        drop(self.0.stdin.take());
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn lines(child: &mut Child) -> Receiver<String> {
    let (tx, rx) = channel();
    let out = child.stdout.take().unwrap();
    std::thread::spawn(move || {
        for line in BufReader::new(out).lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    rx
}

/// The real brain with the scripted fake model, reading its replies from `script`.
/// Only called once `enabled()`: with FREEFALL_WINDOWS_E2E=1 a missing
/// FREEFALL_PYTHON fails the test, so a CI step without it cannot pass by
/// skipping.
fn brain(script: &PathBuf) -> (Proc, String) {
    let python = std::env::var("FREEFALL_PYTHON")
        .expect("FREEFALL_WINDOWS_E2E=1 needs FREEFALL_PYTHON: a Python with the brain installed");
    let root = repo();
    let data = root.join(".scratch").join("fake-brain-windows");
    std::fs::create_dir_all(&data).unwrap();
    let mut child = Command::new(python)
        .arg(root.join("clients").join("scripts").join("fake_brain.py"))
        .args(["--provider", "fake:scripted", "--data-dir"])
        .arg(&data)
        .current_dir(&root)
        .env("FREEFALL_FAKE_SCRIPT_FILE", script)
        .env_remove("OPENAI_API_KEY")
        .env_remove("ANTHROPIC_API_KEY")
        .env_remove("GEMINI_API_KEY")
        .env_remove("OPENROUTER_API_KEY")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .expect("start the fake brain");
    let rx = lines(&mut child);
    let line = rx
        .recv_timeout(Duration::from_secs(30))
        .expect("fake brain printed no port");
    let port = line
        .trim()
        .strip_prefix("PORT ")
        .unwrap_or_else(|| panic!("fake brain said {line:?}"))
        .to_string();
    (Proc(child), format!("ws://127.0.0.1:{port}/v1/session"))
}

struct Fixture {
    _proc: Proc,
    pid: u32,
    out: Receiver<String>,
}

fn fixture() -> Fixture {
    fixture_with_args(&[])
}

fn fixture_with_args(args: &[&str]) -> Fixture {
    fixture_from_path(std::path::Path::new(env!("CARGO_BIN_EXE_freefall-fixture")), args)
}

fn fixture_from_path(path: &std::path::Path, args: &[&str]) -> Fixture {
    let mut child = Command::new(path)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("start the fixture");
    let out = lines(&mut child);
    let ready = out.recv_timeout(Duration::from_secs(10)).expect("fixture not ready");
    let pid = ready
        .strip_prefix("ready pid=")
        .and_then(|p| p.parse().ok())
        .unwrap_or_else(|| panic!("{ready:?}"));
    Fixture {
        _proc: Proc(child),
        pid,
        out,
    }
}

/// Records every tree the real backend returns.
struct RecordingAx {
    inner: Box<dyn Accessibility>,
    trees: Rc<RefCell<Vec<Vec<AxNode>>>>,
    reads: Rc<RefCell<Vec<TargetBinding>>>,
}

impl Accessibility for RecordingAx {
    fn tree(&mut self, target: TargetBinding, region: [f64; 4], frame: [u32; 2]) -> Result<Vec<AxNode>, String> {
        self.reads.borrow_mut().push(target);
        let t = self.inner.tree(target, region, frame)?;
        self.trees.borrow_mut().push(t.clone());
        Ok(t)
    }
    fn act(&mut self, target: TargetBinding, element: &AxElement, action: &AxAction) -> Result<&'static str, String> {
        self.inner.act(target, element, action)
    }
}

/// Owner, width and height of one captured frame.
type FrameRecord = (Option<TargetBinding>, u32, u32);

/// Records the owner and size of every frame.
struct RecordingCapture {
    inner: Box<dyn Capture>,
    frames: Rc<RefCell<Vec<FrameRecord>>>,
}

impl Capture for RecordingCapture {
    fn displays(&self) -> Vec<DisplayInfo> {
        self.inner.displays()
    }
    fn display_bounds(&self, display: u32) -> Option<[f64; 4]> {
        self.inner.display_bounds(display)
    }
    fn windows(&self) -> Vec<WindowInfo> {
        self.inner.windows()
    }
    fn grab(&mut self, display: u32, plan: &CapturePlan) -> Result<Frame, String> {
        let f = self.inner.grab(display, plan)?;
        assert_eq!(&f.jpeg[..2], &[0xFF, 0xD8], "a JPEG");
        self.frames.borrow_mut().push((f.owner, f.width, f.height));
        Ok(f)
    }
}

fn values(nodes: &[AxNode], out: &mut Vec<String>) {
    for n in nodes {
        out.extend(n.value.clone());
        out.extend(n.title.clone());
        out.extend(n.label.clone());
        values(&n.children, out);
    }
}

#[test]
fn private_background_session_types_and_presses_through_ui_automation() {
    if !enabled() {
        return;
    }
    let script = repo().join(".scratch").join("windows-e2e-script.txt");
    std::fs::create_dir_all(script.parent().unwrap()).unwrap();
    std::fs::write(&script, "done \"nothing yet\"\n").unwrap();
    let (_brain, url) = brain(&script);
    win::init().unwrap();
    let fx = fixture();

    let deadline = Instant::now() + Duration::from_secs(10);
    let target = loop {
        match win::find_target("freefall-fixture") {
            Ok(t) => break t,
            Err(e) if Instant::now() > deadline => panic!("{e}"),
            Err(_) => std::thread::sleep(Duration::from_millis(100)),
        }
    };
    assert_eq!(target.pid, fx.pid);

    // A Background session: focus-stealing UIA actions are refused (#747);
    // typing (SetValue) and pressing (Invoke) still run.
    let mut b = win::backends(Some(target), true).unwrap();
    let trees = Rc::new(RefCell::new(Vec::new()));
    let reads = Rc::new(RefCell::new(Vec::new()));
    let frames = Rc::new(RefCell::new(Vec::new()));
    b.ax = Box::new(RecordingAx {
        inner: b.ax,
        trees: trees.clone(),
        reads: reads.clone(),
    });
    b.capture = Box::new(RecordingCapture {
        inner: b.capture,
        frames: frames.clone(),
    });

    let mut cfg = ClientConfig::new(CLIENT_NAME);
    cfg.mode = Mode::Background;
    cfg.scope = CaptureScope::Private {
        display: 1,
        binding: target,
        name: "freefall-fixture".into(),
    };
    assert_eq!(cfg.platform.as_deref(), Some("windows"));
    let t = WsTransport::connect(&url, Duration::from_secs(5)).unwrap();
    let mut c = Client::new(cfg, t, b);
    c.start(Duration::from_secs(10)).unwrap();
    assert!(c.capture_once().unwrap(), "first Private-mode frame: {:?}", c.log);

    // Number the elements exactly as the client did, then script the planner.
    let (owner, w, h) = *frames.borrow().last().unwrap();
    assert_eq!(owner, Some(target), "Private-mode frames come from the target only");
    let tree = trees.borrow().last().unwrap().clone();
    let (table, _) = privacy::element_table(&tree, target, [w, h]);
    let field = table
        .iter()
        .find(|e| e.role == "field")
        .unwrap_or_else(|| panic!("no field in {table:?}"));
    let button = table
        .iter()
        .find(|e| e.title.as_deref() == Some("Press me"))
        .unwrap_or_else(|| panic!("no button in {table:?}"));
    assert_eq!(
        table.iter().filter(|e| e.role == "field").count(),
        1,
        "the password field is never listed: {table:?}"
    );
    std::fs::write(
        &script,
        format!(
            "type #{} \"hello from freefall\"\npress #{}\ndone \"typed and pressed\"\n",
            field.n.unwrap(),
            button.n.unwrap()
        ),
    )
    .unwrap();

    c.send_text("fill in the name and press the button").unwrap();
    let deadline = Instant::now() + Duration::from_secs(40);
    let mut last = Instant::now();
    loop {
        assert!(
            Instant::now() < deadline,
            "task did not finish: {:?} {:?}",
            c.results,
            c.log
        );
        if let Some(BrainEvent::TaskUpdated(t)) = c.pump(Duration::from_millis(100)).unwrap()
            && t.state == "done"
        {
            break;
        }
        if last.elapsed() > Duration::from_millis(500) {
            c.capture_once().unwrap();
            last = Instant::now();
        }
    }
    let via: Vec<String> = c
        .results
        .iter()
        .map(|r| r.observed.as_ref().map(|o| o["via"].to_string()).unwrap_or_default())
        .collect();
    assert!(c.results.iter().all(|r| r.ok), "{:?}", c.results);
    assert!(via.iter().any(|v| v.contains("ax-value")), "{via:?}");
    assert!(via.iter().any(|v| v.contains("ax-press")), "{via:?}");
    let pressed = fx
        .out
        .recv_timeout(Duration::from_secs(5))
        .expect("the fixture saw no press");
    assert_eq!(pressed, "pressed name=hello from freefall");

    // Privacy: the secret never left the client, nothing else was read.
    let mut seen = Vec::new();
    for t in trees.borrow().iter() {
        values(t, &mut seen);
    }
    assert!(
        !seen.iter().any(|v| v.contains(SECRET)),
        "the password field was read: {seen:?}"
    );
    assert!(reads.borrow().iter().all(|r| *r == target));
    assert!(frames.borrow().iter().all(|(o, _, _)| *o == Some(target)));
}

/// Opt-in local fixture only: no brain, no keyboard injection, no external
/// files, and no foreground activation. Verify actual JPEG password pixels,
/// then exact whole-field Background replacement and readback.
#[test]
fn background_fixture_redacts_password_and_replaces_selection() {
    if std::env::var("FREEFALL_WINDOWS_BACKGROUND_FIXTURE").as_deref() != Ok("1") {
        return;
    }
    use windows::Win32::Foundation::{HGLOBAL, RECT};
    use windows::Win32::Graphics::Imaging::{
        CLSID_WICImagingFactory, GUID_WICPixelFormat24bppBGR, IWICImagingFactory, WICDecodeMetadataCacheOnLoad,
    };
    use windows::Win32::System::Com::StructuredStorage::CreateStreamOnHGlobal;
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, STREAM_SEEK_SET};
    use windows::Win32::UI::WindowsAndMessaging::{GetDlgItem, GetForegroundWindow, GetWindowRect};
    win::init().unwrap();
    let foreground = unsafe { GetForegroundWindow() };
    let fx = fixture_with_args(&["--background-fixture"]);
    assert_eq!(unsafe { GetForegroundWindow() }, foreground);
    let target = win::find_target("freefall-fixture").unwrap();
    assert_eq!(target.pid, fx.pid);
    let mut b = win::backends(Some(target), true).unwrap();
    let bounds = b.capture.display_bounds(1).unwrap();
    let windows = b.capture.windows();
    let scope = CaptureScope::Private {
        display: 1,
        binding: target,
        name: "freefall-fixture".into(),
    };
    let plan = privacy::plan_capture(&scope, bounds, &windows).unwrap();
    let framed = b
        .capture
        .grab(1, &plan)
        .expect("private fixture must produce masked pixels");
    assert_eq!(framed.owner, Some(target));
    let root = win::probe::windows()
        .into_iter()
        .find(|(_, w)| w.owner == target && w.on_screen)
        .unwrap()
        .0;
    let field = unsafe { GetDlgItem(Some(win::probe::hwnd(root)), 2) }.unwrap();
    let mut password = RECT::default();
    unsafe { GetWindowRect(field, &mut password) }.unwrap();
    let x = (((password.left + password.right) as f64 / 2.0 - plan.region[0]) * framed.width as f64 / plan.region[2])
        as usize;
    let y = (((password.top + password.bottom) as f64 / 2.0 - plan.region[1]) * framed.height as f64 / plan.region[3])
        as usize;
    assert!(x < framed.width as usize && y < framed.height as usize);
    // SAFETY: the in-memory JPEG is the just-produced disposable fixture frame.
    unsafe {
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).unwrap();
        let stream = CreateStreamOnHGlobal(HGLOBAL::default(), true).unwrap();
        let mut written = 0u32;
        stream
            .Write(
                framed.jpeg.as_ptr().cast(),
                framed.jpeg.len() as u32,
                Some(&mut written),
            )
            .ok()
            .unwrap();
        assert_eq!(written as usize, framed.jpeg.len());
        stream.Seek(0, STREAM_SEEK_SET, None).unwrap();
        let decoder = factory
            .CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnLoad)
            .unwrap();
        let image = decoder.GetFrame(0).unwrap();
        assert_eq!(image.GetPixelFormat().unwrap(), GUID_WICPixelFormat24bppBGR);
        let stride = framed.width * 3;
        let mut pixels = vec![0u8; stride as usize * framed.height as usize];
        image.CopyPixels(std::ptr::null(), stride, &mut pixels).unwrap();
        let at = y * stride as usize + x * 3;
        assert!(
            pixels[at..at + 3].iter().all(|v| *v < 24),
            "password center was not masked"
        );
    }
    assert_eq!(
        b.ax.background_text(target, BackgroundText::SelectAll)
            .unwrap()
            .unwrap(),
        "ax-select-all"
    );
    assert_eq!(
        b.ax.background_text(target, BackgroundText::Type("exact replacement"))
            .unwrap()
            .unwrap(),
        "ax-value"
    );
    let tree = b.ax.tree(target, plan.region, [framed.width, framed.height]).unwrap();
    let mut seen = Vec::new();
    values(&tree, &mut seen);
    assert!(seen.iter().any(|v| v == "exact replacement"), "{seen:?}");
    assert!(
        !seen
            .iter()
            .any(|v| v.contains("old fixture value") || v.contains(SECRET))
    );
    // Ordinary task completion clears selection but retains one verified
    // reversible edit. Undo restores only the exact field and original value.
    let _ = b.ax.background_text(target, BackgroundText::Clear);
    assert_eq!(b.ax.background_text(target, BackgroundText::Undo).unwrap().unwrap(), "ax-undo");
    let tree = b.ax.tree(target, plan.region, [framed.width, framed.height]).unwrap();
    let mut restored = Vec::new();
    values(&tree, &mut restored);
    assert!(restored.iter().any(|v| v == "old fixture value"));
    assert!(b.ax.background_text(target, BackgroundText::Undo).unwrap().is_err());

    // Simulate an independent user modification to this same disposable edit.
    // The verified undo must refuse and preserve the intervening value.
    assert!(b.ax.background_text(target, BackgroundText::SelectAll).unwrap().is_ok());
    assert!(b.ax.background_text(target, BackgroundText::Type("second replacement")).unwrap().is_ok());
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{SendMessageTimeoutW, SMTO_ABORTIFHUNG, SMTO_BLOCK, WM_SETTEXT};
    let edit = unsafe { GetDlgItem(Some(win::probe::hwnd(root)), 1) }.unwrap();
    let intervening: Vec<u16> = "independent user edit".encode_utf16().chain(Some(0)).collect();
    let mut accepted = 0;
    assert_ne!(unsafe { SendMessageTimeoutW(edit, WM_SETTEXT, WPARAM(0), LPARAM(intervening.as_ptr() as isize),
        SMTO_ABORTIFHUNG | SMTO_BLOCK, 500, Some(&mut accepted)) }.0, 0);
    assert_ne!(accepted, 0);
    let refused = b.ax.background_text(target, BackgroundText::Undo).unwrap().unwrap_err();
    assert!(refused.starts_with("undo_stale"), "{refused}");
    let tree = b.ax.tree(target, plan.region, [framed.width, framed.height]).unwrap();
    let mut current = Vec::new();
    values(&tree, &mut current);
    assert!(current.iter().any(|v| v == "independent user edit"));
    let (elements, _) = privacy::element_table(&tree, target, [framed.width, framed.height]);
    let field = elements.iter().find(|entry| entry.value.as_deref() == Some("independent user edit"))
        .expect("actual disposable field missing from accessibility table");
    assert_eq!(b.ax.act(target, field, &AxAction::Insert(" QA".into())).unwrap(), "ax-value");
    let mut buffer = [0u16; 128];
    let mut count = 0;
    assert_ne!(unsafe {
        SendMessageTimeoutW(edit, windows::Win32::UI::WindowsAndMessaging::WM_GETTEXT,
            WPARAM(buffer.len()), LPARAM(buffer.as_mut_ptr() as isize),
            SMTO_ABORTIFHUNG | SMTO_BLOCK, 500, Some(&mut count))
    }.0, 0);
    assert_eq!(String::from_utf16(&buffer[..count]).unwrap(), "independent user edit QA");
    eprintln!("UIA element insert verified independently by native edit readback");
    assert_eq!(unsafe { GetForegroundWindow() }, foreground);

    // Repeated live private frames keep the same secure scope while the
    // editor has changed. Record actual local capture cost for the cadence.
    let mut capture_ms = Vec::new();
    for _ in 0..6 {
        let started = std::time::Instant::now();
        b.capture.refresh();
        let current = privacy::plan_capture(&scope, b.capture.display_bounds(1).unwrap(), &b.capture.windows()).unwrap();
        let fresh = b.capture.grab(1, &current).expect("fresh private frame");
        assert_eq!(fresh.owner, Some(target));
        assert!(!fresh.jpeg.is_empty());
        capture_ms.push(started.elapsed().as_millis());
    }
    eprintln!("private redacted frame capture ms: {capture_ms:?}");
    assert_eq!(unsafe { GetForegroundWindow() }, foreground);
}

/// Exact App Paths registration and closed GUI launch on a disposable app.
/// The fixture gets native Background input without external screen capture.
#[test]
fn closed_registered_fixture_launches_without_focus_theft_and_edits() {
    if std::env::var("FREEFALL_WINDOWS_CLOSED_FIXTURE").as_deref() != Ok("1") { return; }
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, PostMessageW, WM_CLOSE};

    struct Registration {
        reg: PathBuf,
        key: String,
        name: String,
        image: PathBuf,
    }
    impl Drop for Registration {
        fn drop(&mut self) {
            if let Ok(target) = win::find_target(&self.name)
                && let Ok(expected) = self.image.canonicalize()
                && win::probe::image_path(target.pid).and_then(|path| PathBuf::from(path).canonicalize().ok()) == Some(expected)
            {
                for (hwnd, _) in win::probe::windows().into_iter().filter(|(_, window)| window.owner == target) {
                    if win::revalidate_target(target, hwnd).is_ok() {
                        let _ = unsafe { PostMessageW(Some(win::probe::hwnd(hwnd)), WM_CLOSE, WPARAM(0), LPARAM(0)) };
                    }
                }
                let until = Instant::now() + Duration::from_secs(2);
                while win::probe::start_time(target.pid) == Some(target.start_time) && Instant::now() < until {
                    std::thread::sleep(Duration::from_millis(25));
                }
            }
            let _ = Command::new(&self.reg).args(["delete", &self.key, "/f"]).output();
            let _ = std::fs::remove_file(&self.image);
            if let Some(dir) = self.image.parent() { let _ = std::fs::remove_dir(dir); }
        }
    }

    win::init().unwrap();
    let foreground = unsafe { GetForegroundWindow() };
    let name = format!("WinFallClosedFixture-{}", std::process::id());
    let dir = std::env::temp_dir().join(&name);
    std::fs::create_dir(&dir).unwrap();
    let image = dir.join(format!("{name}.exe"));
    std::fs::copy(env!("CARGO_BIN_EXE_freefall-fixture"), &image).unwrap();
    let reg = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32/reg.exe");
    let key = format!(r"HKCU\Software\Microsoft\Windows\CurrentVersion\App Paths\{name}.exe");
    assert!(!Command::new(&reg).args(["query", &key]).output().unwrap().status.success(), "unique test key already exists");
    assert!(Command::new(&reg).args(["add", &key, "/ve", "/t", "REG_SZ", "/d"])
        .arg(&image).arg("/f").output().unwrap().status.success());
    let registration = Registration { reg, key, name: name.clone(), image };
    assert!(win::find_target(&name).is_err(), "fixture must initially be closed");

    let mut background = win::backends(None, true).unwrap();
    let start = Instant::now();
    let target = background.input.open_app(&name, Mode::Background, None).unwrap();
    assert_eq!(win::find_target(&name).unwrap(), target);
    assert_eq!(unsafe { GetForegroundWindow() }, foreground);
    assert!(background.input.background_target_valid(target));
    let single = win::probe::windows().into_iter().find(|(_, window)| window.owner == target && window.on_screen).unwrap();
    let mut private = win::backends(Some(target), true).unwrap();
    assert_eq!(private.ax.background_text(target, BackgroundText::SelectAll).unwrap().unwrap(), "ax-select-all");
    assert_eq!(private.ax.background_text(target, BackgroundText::Type("launched fixture")).unwrap().unwrap(), "ax-value");
    let tree = private.ax.tree(target, single.1.rect, [440, 200]).unwrap();
    let mut observed = Vec::new();
    values(&tree, &mut observed);
    assert!(observed.iter().any(|text| text == "launched fixture"));
    assert!(!observed.iter().any(|text| text.contains(SECRET)));
    assert_eq!(unsafe { GetForegroundWindow() }, foreground);
    eprintln!("closed App Paths launch plus verified private edit: {} ms", start.elapsed().as_millis());
    drop(registration);
    assert_eq!(unsafe { GetForegroundWindow() }, foreground);
}

/// Two actual disposable no-activate apps, real Win32 target routing and
/// editing, with only a synthetic image sent to an in-memory local brain.
#[test]
fn screen_background_switches_two_real_disposable_apps_without_focus_theft() {
    if std::env::var("FREEFALL_WINDOWS_DYNAMIC_FIXTURE").as_deref() != Ok("1") {
        return;
    }
    use freefall_client_core::fakes::FakeCapture;
    use freefall_client_core::transport::{Incoming, Transport, mem_pair};
    use serde_json::{Value, json};
    use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

    win::init().unwrap();
    let foreground = unsafe { GetForegroundWindow() };
    let dir = std::env::temp_dir().join(format!("WinFallDynamicFixture-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let alpha_path = dir.join("WinFallDynamicAlpha.exe");
    let beta_path = dir.join("WinFallDynamicBeta.exe");
    let bootstrap_path = dir.join("WinFallDynamicBootstrap.exe");
    // A fresh unselected Desktop can attach its initial auxiliary windows
    // to the first GUI process. Give those windows a separate fixture owner.
    let bootstrap = if std::env::var("FREEFALL_WINDOWS_DYNAMIC_ALTERNATE_DESKTOP").as_deref() == Ok("1") {
        std::fs::copy(env!("CARGO_BIN_EXE_freefall-fixture"), &bootstrap_path).unwrap();
        Some(fixture_from_path(&bootstrap_path, &["--background-fixture", "--fixture-position=1800,900"]))
    } else {
        None
    };
    std::fs::copy(env!("CARGO_BIN_EXE_freefall-fixture"), &alpha_path).unwrap();
    std::fs::copy(env!("CARGO_BIN_EXE_freefall-fixture"), &beta_path).unwrap();
    let alpha = fixture_from_path(&alpha_path, &["--background-fixture", "--fixture-position=80,650"]);
    let beta = fixture_from_path(&beta_path, &["--background-fixture", "--fixture-position=800,650"]);
    assert_eq!(unsafe { GetForegroundWindow() }, foreground);
    let alpha_target = win::find_target("WinFallDynamicAlpha").unwrap();
    let beta_target = win::find_target("WinFallDynamicBeta").unwrap();
    assert_eq!(alpha_target.pid, alpha.pid);
    assert_eq!(beta_target.pid, beta.pid);
    let mut backends = win::backends(None, true).unwrap();
    let region = backends.capture.display_bounds(1).unwrap();
    let mut fake = FakeCapture::new();
    fake.display.origin = [region[0], region[1]];
    fake.display.width_pt = region[2];
    fake.display.height_pt = region[3];
    fake.windows = backends
        .capture
        .windows()
        .into_iter()
        .filter(|window| window.owner == alpha_target || window.owner == beta_target)
        .collect();
    let beta_window = fake
        .windows
        .iter()
        .find(|w| w.owner == beta_target && w.on_screen)
        .unwrap();
    let gx = beta_window.rect[0] + beta_window.rect[2] / 2.0;
    let gy = beta_window.rect[1] + beta_window.rect[3] / 2.0;
    eprintln!("dynamic fixture windows: {:?}, beta point=({gx},{gy}), shared display={region:?}", fake.windows);
    let hit = unsafe { windows::Win32::UI::WindowsAndMessaging::WindowFromPoint(windows::Win32::Foundation::POINT { x: gx as i32, y: gy as i32 }) };
    eprintln!("dynamic beta hit pid={} class={}", win::probe::pid_of(hit), win::probe::class_name(hit));
    assert_eq!(backends.input.background_target_at(gx, gy).unwrap(), beta_target);
    let px = ((gx - region[0]) * 1280.0 / region[2]).floor() as i64;
    let py = ((gy - region[1]) * 800.0 / region[3]).floor() as i64;
    // Alternate desktop tests may see additional system-created windows for
    // one fixture PID, making app-name launch intentionally ineligible. The
    // independent closed-app test covers open; this variant tests point
    // routing to both actual visible app identities on the disposable desktop.
    let alpha_command = if std::env::var("FREEFALL_WINDOWS_DYNAMIC_POINT_ONLY").as_deref() == Ok("1") {
        let alpha_window = fake.windows.iter().find(|window| {
            window.owner == alpha_target && window.on_screen && window.rect[2] >= 440.0 && window.rect[3] >= 200.0
        }).unwrap();
        let ax = alpha_window.rect[0] + alpha_window.rect[2] / 2.0;
        let ay = alpha_window.rect[1] + alpha_window.rect[3] / 2.0;
        assert_eq!(backends.input.background_target_at(ax, ay).unwrap(), alpha_target);
        let point_x = ((ax - region[0]) * 1280.0 / region[2]).floor() as i64;
        let point_y = ((ay - region[1]) * 800.0 / region[3]).floor() as i64;
        format!("move {point_x} {point_y}")
    } else {
        "open \"WinFallDynamicAlpha\"".to_string()
    };
    backends.capture = Box::new(fake);
    let (client_end, mut brain) = mem_pair();
    let mut cfg = ClientConfig::new(CLIENT_NAME);
    cfg.mode = Mode::Background;
    cfg.background_screen_consent = true;
    brain.send_text(json!({"type":"session.created","session":"s_dynamic","ts":0,"data":{"session":"s_dynamic","brain":"fixture"}}).to_string()).unwrap();
    let mut client = Client::new(cfg, client_end, backends);
    client.start(Duration::from_secs(1)).unwrap();
    while brain.recv(Duration::from_millis(20)).unwrap().is_some() {}
    assert!(client.capture_once().unwrap());
    while brain.recv(Duration::from_millis(20)).unwrap().is_some() {}
    brain
        .send_text(
            json!({"type":"computer.commands","session":"s_dynamic","ts":0,"data":{"cmds":[
                {"cmd_id":"a-target","line":alpha_command,"frame_seq":1},
                {"cmd_id":"a-select","line":"press ctrl+a","frame_seq":1},
                {"cmd_id":"a-value","line":"type \"alpha value\"","frame_seq":1},
                {"cmd_id":"b-point","line":format!("move {px} {py}"),"frame_seq":1},
                {"cmd_id":"b-select","line":"press ctrl+a","frame_seq":1},
                {"cmd_id":"b-value","line":"type \"beta value\"","frame_seq":1}
            ]}})
            .to_string(),
        )
        .unwrap();
    client.pump(Duration::from_secs(1)).unwrap();
    let mut results = Vec::new();
    while let Some(message) = brain.recv(Duration::from_millis(50)).unwrap() {
        if let Incoming::Text(text) = message {
            let event: Value = serde_json::from_str(&text).unwrap();
            if event["type"] == "computer.command.results" {
                results.extend(event["data"]["results"].as_array().unwrap().iter().cloned());
            }
        }
    }
    assert_eq!(results.len(), 6);
    assert!(results.iter().all(|r| r["ok"] == true), "{results:?}");
    let mut ax = win::ax::WinAx::new(true).unwrap();
    for (target, expected) in [(alpha_target, "alpha value"), (beta_target, "beta value")] {
        let tree = ax.tree(target, region, [1280, 800]).unwrap();
        let mut read = Vec::new();
        values(&tree, &mut read);
        assert!(read.iter().any(|v| v == expected), "{read:?}");
    }
    assert_eq!(unsafe { GetForegroundWindow() }, foreground);
    drop(client);
    drop(alpha);
    drop(beta);
    if let Some(bootstrap) = bootstrap {
        drop(bootstrap);
        std::fs::remove_file(bootstrap_path).unwrap();
    }
    std::fs::remove_file(alpha_path).unwrap();
    std::fs::remove_file(beta_path).unwrap();
    std::fs::remove_dir(dir).unwrap();
}

#[test]
fn full_screen_capture_sends_the_primary_display() {
    if !enabled() {
        return;
    }
    // Each step is logged first, so a crash in native code names its call.
    eprintln!("capture e2e: backends");
    win::init().unwrap();
    let mut b = win::backends(None, false).unwrap();
    let bounds = b.capture.display_bounds(1).unwrap();
    eprintln!("capture e2e: display 1 is {bounds:?}, grabbing");
    let plan = privacy::plan_capture(&CaptureScope::FullScreen { display: 1 }, bounds, &[]).unwrap();
    let f = b.capture.grab(1, &plan).unwrap();
    eprintln!("capture e2e: frame {}x{}", f.width, f.height);
    assert_eq!(&f.jpeg[..2], &[0xFF, 0xD8]);
    assert_eq!(f.owner, None);
    assert!(f.width as f64 <= bounds[2] && f.width <= 1920 && f.height > 0);
}

#[test]
fn the_hooks_see_the_users_escape_twice_and_ignore_the_agents() {
    if !enabled() {
        return;
    }
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput, VK_ESCAPE,
    };
    let monitor = win::monitor::Monitor::start().unwrap();
    let esc = |extra: usize| {
        let key = |flags| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VK_ESCAPE,
                    wScan: 0,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: extra,
                },
            },
        };
        let inputs = [key(KEYBD_EVENT_FLAGS(0)), key(KEYEVENTF_KEYUP)];
        // SAFETY: two initialized keyboard records.
        unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) };
        std::thread::sleep(Duration::from_millis(50));
    };
    // The agent's own Esc (tagged) twice: ignored.
    esc(freefall_windows::keys::EXTRA_INFO);
    esc(freefall_windows::keys::EXTRA_INFO);
    std::thread::sleep(Duration::from_millis(200));
    let mut a = InputArbiter::new();
    let decisions: Vec<Decision> = monitor.drain().into_iter().map(|e| a.observe(e, true)).collect();
    assert!(!decisions.is_empty(), "the hooks saw nothing");
    assert!(decisions.iter().all(|d| *d == Decision::Ignore), "{decisions:?}");
    // The same keys untagged (as if the user pressed them): Esc twice stops everything.
    esc(0);
    esc(0);
    std::thread::sleep(Duration::from_millis(200));
    let decisions: Vec<Decision> = monitor.drain().into_iter().map(|e| a.observe(e, true)).collect();
    assert!(decisions.contains(&Decision::KillAll), "{decisions:?}");
}

/// Drive mode is not reachable from the binary yet (runner.rs refuses it);
/// this drives the real input backend directly on the runner's desktop.
#[test]
fn drive_holds_are_tracked_released_and_kept_on_the_target() {
    if !enabled() {
        return;
    }
    use freefall_client_core::plan::PlannedEvent;
    use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    win::init().unwrap();
    let fx = fixture();
    let deadline = Instant::now() + Duration::from_secs(10);
    let target = loop {
        match win::find_target("freefall-fixture") {
            Ok(t) => break t,
            Err(e) if Instant::now() > deadline => panic!("{e}"),
            Err(_) => std::thread::sleep(Duration::from_millis(100)),
        }
    };
    assert_eq!(target.pid, fx.pid);
    let mut b = win::backends(Some(target), false).unwrap();
    // SAFETY: reads key state only.
    let lshift_down = || unsafe { GetAsyncKeyState(0xA0) } < 0;

    // Full screen drive: hold shift, then a second post is not blocked by
    // the agent's own shift (the modifier guard leaves it out).
    let hold = [PlannedEvent::KeyDown { key: "shift".into() }];
    assert_eq!(b.input.post(&hold, Mode::Drive, None).unwrap(), "hid-events");
    assert!(lshift_down());
    assert_eq!(b.input.held(), ["shift"]);
    assert!(
        b.input
            .post(&[PlannedEvent::Sleep { ms: 1 }], Mode::Drive, None)
            .is_ok(),
        "own hold is not the user's"
    );
    // Esc twice, takeover and exit all go through release_all.
    assert_eq!(b.input.release_all().unwrap(), ["shift"]);
    assert!(!lshift_down(), "shift is up again");
    assert!(b.input.held().is_empty());

    // Private mode drive: a point far outside the fixture's window is refused
    // before anything is sent (the fixture sits at 120,120, 440x200).
    let away = [
        PlannedEvent::MouseMove { x: 5.0, y: 5.0 },
        PlannedEvent::MouseDown {
            button: freefall_client_core::lines::Button::Left,
        },
    ];
    assert!(
        b.input
            .post(&away, Mode::Drive, Some(target))
            .unwrap_err()
            .contains("off_target_window")
    );
    assert!(b.input.held().is_empty(), "nothing went down");
}

/// Explicitly opt in only on a reserved two-monitor desktop. The two full-screen
/// synthetic fixtures cover the active monitors; frame bytes stay in memory and
/// are discarded immediately. No external brain, provider, or screenshot file.
#[test]
fn desktop_drive_two_disposable_monitors() {
    if std::env::var("FREEFALL_WINDOWS_DESKTOP_DRIVE_FIXTURE").as_deref() != Ok("1") { return; }
    use freefall_client_core::{owner, transport::{Incoming, Transport, mem_pair}};
    use freefall_client_core::protocol::{encode, ev};
    use serde_json::{Value, json};
    use windows::Win32::Foundation::{HWND, POINT};
    use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, GetForegroundWindow, GetWindowThreadProcessId, SetCursorPos, SetForegroundWindow, WindowFromPoint};
    struct Restore { window: HWND, cursor: POINT }
    impl Drop for Restore {
        fn drop(&mut self) {
            unsafe { let _ = SetForegroundWindow(self.window); let _ = SetCursorPos(self.cursor.x, self.cursor.y); }
        }
    }
    win::init().unwrap();
    let mut saved = Restore { window: unsafe { GetForegroundWindow() }, cursor: POINT::default() };
    unsafe { GetCursorPos(&mut saved.cursor) }.unwrap();
    let displays = win::backends(None, false).unwrap().capture.displays();
    assert_eq!(displays.len(), 2, "requires exactly two reserved monitors");
    let launch = |d: &DisplayInfo| fixture_with_args(&[
        &format!("--fixture-position={},{}", d.origin[0] as i32, d.origin[1] as i32),
        &format!("--fixture-drive-size={},{}", d.width_pt as i32, d.height_pt as i32),
    ]);
    let first = launch(&displays[0]);
    let second = launch(&displays[1]);
    let pid_at = |point: POINT| unsafe {
        let mut pid = 0;
        GetWindowThreadProcessId(WindowFromPoint(point), Some(&mut pid));
        pid
    };
    let points = |d: &DisplayInfo| {
        let point = |x, y| POINT { x: d.origin[0] as i32 + x, y: d.origin[1] as i32 + y };
        [point(150,25), point(150,65), point(150,126), point(d.width_pt as i32 - 5,d.height_pt as i32 - 5)]
    };
    let one = points(&displays[0]);
    let two = points(&displays[1]);
    // Check every exact operation point and far corners before capture or input.
    for (points, pid) in [(one, first.pid), (two, second.pid)] {
        for point in points { assert_eq!(pid_at(point), pid, "fixture is not at every required point"); }
    }
    let backends = win::desktop_drive_backends(1920).unwrap();
    let region = backends.capture.display_bounds(1).unwrap();
    let (end, mut brain) = mem_pair();
    let token = owner::random_hex().unwrap();
    let brain_token = token.clone();
    let greet = std::thread::spawn(move || {
        let Incoming::Text(create) = brain.recv(Duration::from_secs(5)).unwrap().unwrap() else { panic!("expected session create") };
        let create: Value = serde_json::from_str(&create).unwrap();
        let nonce = create["data"]["owner_nonce"].as_str().unwrap();
        assert_eq!(create["data"]["owner_proof"], owner::proof(&brain_token, owner::Role::App, nonce));
        let response = json!({"session":"s_desktop_fixture", "brain":"fixture", "owner_proof":owner::proof(&brain_token, owner::Role::Brain, nonce)});
        brain.send_text(encode(ev::SESSION_CREATED, Some("s_desktop_fixture"), 0.0, 1, &response)).unwrap();
        brain
    });
    let mut cfg = ClientConfig::new(CLIENT_NAME);
    cfg.platform = Some("windows".into());
    cfg.mode = Mode::Drive;
    cfg.drive_consent = true;
    cfg.desktop_drive_consent = true;
    cfg.owner_token = Some(token);
    let mut client = Client::new(cfg, end, backends);
    client.start(Duration::from_secs(5)).unwrap();
    let mut brain = greet.join().unwrap();
    let monitor = win::monitor::Monitor::start().unwrap();
    client.set_user_monitor(Box::new(move || monitor.drain()));
    let capture = |client: &mut Client<_>, brain: &mut _| {
        assert!(client.capture_once().unwrap(), "physical capture held: {:?}", client.log);
        loop {
            if let Incoming::Text(text) = Transport::recv(brain, Duration::from_secs(2)).unwrap().unwrap() {
                let message: Value = serde_json::from_str(&text).unwrap();
                if message["type"] == "media.frame.meta" { break message["data"].clone(); }
            }
        }
    };
    let click = |frame: &Value, position: POINT, pid| {
        assert_eq!(pid_at(position), pid, "global pointer no longer over expected fixture");
        let x = ((position.x as f64-region[0])*frame["width"].as_f64().unwrap()/region[2]).floor() as i64;
        let y = ((position.y as f64-region[1])*frame["height"].as_f64().unwrap()/region[3]).floor() as i64;
        format!("click {x} {y}")
    };
    let mut counter = 0u64;
    let mut command = |client: &mut Client<_>, brain: &mut _, frame: &Value, line: &str, expected: bool| {
        counter += 1;
        let id = format!("fixture-{counter}");
        let body = json!({"cmds":[{"cmd_id":id,"line":line,"frame_seq":frame["seq"],"mode":"drive"}]});
        Transport::send_text(brain, encode(ev::COMMANDS, Some("s_desktop_fixture"), 0.0, counter+1, &body)).unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            client.pump(Duration::from_millis(20)).unwrap();
            if let Some(result) = client.results.iter().find(|r| r.cmd_id == id) {
                assert_eq!(result.ok, expected, "{line}: {:?}", result.error);
                break;
            }
            assert!(Instant::now() < deadline, "no command result for {line}");
        }
        // Drop any pending result metadata. Binary frames are drained by capture().
        while Transport::recv(brain, Duration::ZERO).unwrap().is_some() {}
    };
    let foreground_pid = || unsafe { let mut pid=0; GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut pid)); pid };
    let frame = capture(&mut client, &mut brain);
    command(&mut client, &mut brain, &frame, &click(&frame, one[0],first.pid), true);
    assert_eq!(foreground_pid(), first.pid);
    let frame = capture(&mut client, &mut brain);
    command(&mut client, &mut brain, &frame, "type alpha", true);
    command(&mut client, &mut brain, &frame, &click(&frame, one[2],first.pid), true);
    assert_eq!(first.out.recv_timeout(Duration::from_secs(2)).unwrap(), "pressed name=alpha");
    command(&mut client, &mut brain, &frame, &click(&frame, two[0],second.pid), true);
    assert_eq!(foreground_pid(), second.pid);
    command(&mut client, &mut brain, &frame, "type stale", false);
    let frame = capture(&mut client, &mut brain);
    command(&mut client, &mut brain, &frame, "type beta", true);
    command(&mut client, &mut brain, &frame, &click(&frame, two[1],second.pid), false);
    command(&mut client, &mut brain, &frame, &click(&frame, two[2],second.pid), true);
    assert_eq!(second.out.recv_timeout(Duration::from_secs(2)).unwrap(), "pressed name=beta");
    eprintln!("Desktop Drive: actual two-monitor pointer and correct text readback, stale foreground and secure field refused");
    client.stop_now().unwrap();
}

/// Ten seconds of real private Windows capture, metadata and AX delivery to an
/// in-process sink. This never activates the fixture, reads a microphone,
/// injects input, saves pixels, or connects to any provider.
#[test]
fn private_fixture_capture_rate() {
    if std::env::var("FREEFALL_WINDOWS_PRIVATE_CAPTURE_RATE").as_deref() != Ok("1") { return; }
    use freefall_client_core::transport::{Incoming, Transport, mem_pair};
    use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
    win::init().unwrap();
    let foreground = unsafe { GetForegroundWindow() };
    let fx = fixture_with_args(&["--background-fixture"]);
    assert_eq!(unsafe { GetForegroundWindow() }, foreground);
    let target = win::find_target("freefall-fixture").unwrap();
    assert_eq!(target.pid, fx.pid);
    let backends = win::backends(Some(target), true).unwrap();
    let mut cfg = ClientConfig::new(CLIENT_NAME);
    cfg.mode = Mode::Background;
    cfg.scope = CaptureScope::Private { display: 1, binding: target, name: "freefall-fixture".into() };
    let (end, mut brain) = mem_pair();
    let mut client = Client::new(cfg, end, backends);
    let start = Instant::now();
    let deadline = start + Duration::from_secs(10);
    let mut durations = Vec::new();
    let mut frames = 0;
    while Instant::now() < deadline {
        let started = Instant::now();
        assert!(client.capture_once().unwrap(), "private capture held: {:?}", client.log);
        let finished = Instant::now();
        let mut saw_binary = false;
        while let Some(incoming) = brain.recv(Duration::ZERO).unwrap() {
            if let Incoming::Binary(_) = incoming { saw_binary = true; }
        }
        assert!(saw_binary, "no in-memory frame");
        frames += 1;
        let duration = finished.duration_since(started);
        durations.push(duration.as_millis());
        let delay = Duration::from_millis(200).saturating_sub(duration).max(duration.min(Duration::from_secs(1)));
        std::thread::sleep(delay.min(deadline.saturating_duration_since(Instant::now())));
    }
    assert_eq!(unsafe { GetForegroundWindow() }, foreground);
    durations.sort_unstable();
    let elapsed = start.elapsed().as_secs_f64();
    eprintln!("private capture: frames={frames} elapsed_s={elapsed:.3} frames_per_minute={:.1} median_scan_ms={} max_scan_ms={}",
        60.0 * frames as f64 / elapsed, durations[durations.len()/2], durations.last().unwrap());
}

/// Independent real private-capture check for the negotiated reuse protocol.
/// No screen-wide capture, input injection, foreground activation or provider.
#[test]
fn private_fixture_changed_frame_delivery() {
    if std::env::var("FREEFALL_WINDOWS_PRIVATE_FRAME_REUSE").as_deref() != Ok("1") {
        return;
    }
    use freefall_client_core::media::{self, MediaKind};
    use freefall_client_core::transport::{Incoming, Transport, mem_pair};
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        GetDlgItem, GetForegroundWindow, SendMessageTimeoutW, SMTO_ABORTIFHUNG, SMTO_BLOCK,
        WM_GETTEXT, WM_SETTEXT,
    };
    win::init().unwrap();
    let foreground = unsafe { GetForegroundWindow() };
    let fx = fixture_with_args(&["--background-fixture"]);
    let target = win::find_target("freefall-fixture").unwrap();
    assert_eq!(target.pid, fx.pid);
    let root = win::probe::windows().into_iter().find(|(_, w)| w.owner == target && w.on_screen).unwrap().0;
    let edit = unsafe { GetDlgItem(Some(win::probe::hwnd(root)), 1) }.unwrap();
    let backends = win::backends(Some(target), true).unwrap();
    let mut cfg = ClientConfig::new(CLIENT_NAME);
    cfg.mode = Mode::Background;
    cfg.scope = CaptureScope::Private { display: 1, binding: target, name: "freefall-fixture".into() };
    let (end, mut brain) = mem_pair();
    let mut client = Client::new(cfg, end, backends);
    brain.send_text(serde_json::json!({
        "type": "session.created", "data": {"session": "qa", "brain": "fixture", "frame_reuse": true}
    }).to_string()).unwrap();
    client.start(Duration::from_secs(1)).unwrap();
    let Some(Incoming::Text(create)) = brain.recv(Duration::ZERO).unwrap() else { panic!("no session create"); };
    assert!(create.contains("frame.reuse"));
    let mut previous_seq = 0;
    let mut previous_time = -1.0;
    let mut capture = || {
        assert!(client.capture_once().unwrap(), "private frame held: {:?}", client.log);
        let Some(Incoming::Binary(bytes)) = brain.recv(Duration::ZERO).unwrap() else { panic!("no observation"); };
        let (kind, _, seq, payload) = media::decode(&bytes).unwrap();
        assert_eq!(seq, previous_seq + 1);
        if kind == MediaKind::ScreenReuse {
            assert_eq!(payload, &previous_seq.to_be_bytes());
        } else {
            assert_eq!(kind, MediaKind::ScreenFrame);
            assert_eq!(&payload[..2], &[0xff, 0xd8]);
        }
        let Some(Incoming::Text(meta)) = brain.recv(Duration::ZERO).unwrap() else { panic!("no frame metadata"); };
        let meta: serde_json::Value = serde_json::from_str(&meta).unwrap();
        assert_eq!(meta["data"]["seq"], seq);
        let time = meta["data"]["captured"].as_f64().unwrap();
        assert!(time > previous_time);
        previous_time = time;
        previous_seq = seq;
        while brain.recv(Duration::ZERO).unwrap().is_some() {}
        (kind, payload.to_vec())
    };
    let (kind, initial) = capture();
    assert_eq!(kind, MediaKind::ScreenFrame);
    let wait_for_reuse = |capture: &mut dyn FnMut() -> (MediaKind, Vec<u8>)| {
        for _ in 0..15 {
            std::thread::sleep(Duration::from_millis(100));
            if capture().0 == MediaKind::ScreenReuse { return; }
        }
        panic!("unchanged private fixture never emitted an image reference");
    };
    wait_for_reuse(&mut capture);
    let value: Vec<u16> = "QA changed frame".encode_utf16().chain(Some(0)).collect();
    let mut accepted = 0;
    assert_ne!(unsafe {
        SendMessageTimeoutW(edit, WM_SETTEXT, WPARAM(0), LPARAM(value.as_ptr() as isize),
            SMTO_ABORTIFHUNG | SMTO_BLOCK, 500, Some(&mut accepted))
    }.0, 0);
    assert_ne!(accepted, 0);
    let mut buffer = [0u16; 64];
    let mut count = 0;
    assert_ne!(unsafe {
        SendMessageTimeoutW(edit, WM_GETTEXT, WPARAM(buffer.len()), LPARAM(buffer.as_mut_ptr() as isize),
            SMTO_ABORTIFHUNG | SMTO_BLOCK, 500, Some(&mut count))
    }.0, 0);
    assert_eq!(String::from_utf16(&buffer[..count]).unwrap(), "QA changed frame");
    let mut observed_change = false;
    for _ in 0..15 {
        std::thread::sleep(Duration::from_millis(100));
        let (kind, jpeg) = capture();
        if kind == MediaKind::ScreenFrame && jpeg != initial {
            observed_change = true;
            break;
        }
    }
    assert!(observed_change, "native edit never appeared in a new JPEG");
    wait_for_reuse(&mut capture);
    assert_eq!(unsafe { GetForegroundWindow() }, foreground);
    eprintln!("verified real private frame reuse, fresh sequence/timestamps, changed JPEG, independent native edit readback and unchanged foreground");
}

/// Opt-in only: native, nonactivating, disposable private text edits. Exercise
/// eight-step history and independent native readback without screenshots or an
/// external brain, and prove failed or invalidated chains cannot be reused.
#[test]
fn private_fixture_multi_step_native_undo() {
    if std::env::var("FREEFALL_WINDOWS_PRIVATE_UNDO_CHAIN").as_deref() != Ok("1") { return; }
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{GetDlgItem, GetForegroundWindow, SendMessageTimeoutW, SMTO_ABORTIFHUNG, SMTO_BLOCK, WM_GETTEXT, WM_SETTEXT};
    win::init().unwrap();
    let foreground = unsafe { GetForegroundWindow() };
    let fx = fixture_with_args(&["--background-fixture"]);
    let target = win::find_target("freefall-fixture").unwrap();
    assert_eq!(target.pid, fx.pid);
    let root = win::probe::windows().into_iter().find(|(_, w)| w.owner == target && w.on_screen).unwrap().0;
    let edit = unsafe { GetDlgItem(Some(win::probe::hwnd(root)), 1) }.unwrap();
    let read = || {
        let mut buffer = [0u16; 512];
        let mut count = 0;
        assert_ne!(unsafe { SendMessageTimeoutW(edit, WM_GETTEXT, WPARAM(buffer.len()), LPARAM(buffer.as_mut_ptr() as isize), SMTO_ABORTIFHUNG | SMTO_BLOCK, 500, Some(&mut count)) }.0, 0);
        String::from_utf16(&buffer[..count]).unwrap()
    };
    let direct_edit = |text: &str| {
        let value: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
        let mut accepted = 0;
        assert_ne!(unsafe { SendMessageTimeoutW(edit, WM_SETTEXT, WPARAM(0), LPARAM(value.as_ptr() as isize), SMTO_ABORTIFHUNG | SMTO_BLOCK, 500, Some(&mut accepted)) }.0, 0);
        assert_ne!(accepted, 0);
    };
    let mut backends = win::backends(Some(target), true).unwrap();
    let ax = backends.ax.as_mut();
    let replace = |ax: &mut dyn Accessibility, text: &str| {
        assert_eq!(ax.background_text(target, BackgroundText::SelectAll).unwrap().unwrap(), "ax-select-all");
        assert_eq!(ax.background_text(target, BackgroundText::Type(text)).unwrap().unwrap(), "ax-value");
        assert_eq!(read(), text);
        let _ = ax.background_text(target, BackgroundText::Clear);
    };
    assert_eq!(read(), "old fixture value");
    for text in ["green", "purple", "orange"] { replace(ax, text); }
    for expected in ["purple", "green", "old fixture value"] {
        assert_eq!(ax.background_text(target, BackgroundText::Undo).unwrap().unwrap(), "ax-undo");
        assert_eq!(read(), expected);
    }
    assert!(ax.background_text(target, BackgroundText::Undo).unwrap().is_err());
    for i in 1..=10 { replace(ax, &format!("step {i}")); }
    for i in (2..=9).rev() {
        assert_eq!(ax.background_text(target, BackgroundText::Undo).unwrap().unwrap(), "ax-undo");
        assert_eq!(read(), format!("step {i}"));
    }
    assert!(ax.background_text(target, BackgroundText::Undo).unwrap().is_err());
    replace(ax, "later alpha");
    replace(ax, "later beta");
    direct_edit("independent change");
    assert!(ax.background_text(target, BackgroundText::Undo).unwrap().unwrap_err().starts_with("undo_stale"));
    assert_eq!(read(), "independent change");
    assert!(ax.background_text(target, BackgroundText::Undo).unwrap().is_err());
    replace(ax, "new alpha");
    direct_edit("new independent change");
    replace(ax, "new beta");
    assert_eq!(ax.background_text(target, BackgroundText::Undo).unwrap().unwrap(), "ax-undo");
    assert_eq!(read(), "new independent change");
    assert!(ax.background_text(target, BackgroundText::Undo).unwrap().is_err());
    replace(ax, "before stop");
    ax.forget_background_undo();
    assert!(ax.background_text(target, BackgroundText::Undo).unwrap().is_err());
    assert_eq!(read(), "before stop");
    assert_eq!(unsafe { GetForegroundWindow() }, foreground);
    eprintln!("verified 3-step native undo, eight-step bound, independent edits, fresh chain, stop invalidation and unchanged foreground");
}

/// Real private checkbox changes, verified by HWND state rather than UIA ack.
#[test]
fn private_fixture_native_checkbox_undo() {
    if std::env::var("FREEFALL_WINDOWS_PRIVATE_TOGGLE_UNDO").as_deref() != Ok("1") {
        return;
    }
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        BM_GETCHECK, BM_SETCHECK, GetDlgItem, GetForegroundWindow, SendMessageTimeoutW,
        SMTO_ABORTIFHUNG, SMTO_BLOCK,
    };
    win::init().unwrap();
    let foreground = unsafe { GetForegroundWindow() };
    let fx = fixture_with_args(&["--background-fixture", "--toggle-fixture"]);
    let target = win::find_target("freefall-fixture").unwrap();
    assert_eq!(target.pid, fx.pid);
    let (root, window) = win::probe::windows().into_iter()
        .find(|(_, window)| window.owner == target && window.on_screen).unwrap();
    let checkbox = unsafe { GetDlgItem(Some(win::probe::hwnd(root)), 4) }.unwrap();
    let read = || {
        let mut state = 0;
        assert_ne!(unsafe {
            SendMessageTimeoutW(checkbox, BM_GETCHECK, WPARAM(0), LPARAM(0),
                SMTO_ABORTIFHUNG | SMTO_BLOCK, 500, Some(&mut state))
        }.0, 0);
        state
    };
    let external_set = |state| {
        assert_ne!(unsafe {
            SendMessageTimeoutW(checkbox, BM_SETCHECK, WPARAM(state), LPARAM(0),
                SMTO_ABORTIFHUNG | SMTO_BLOCK, 500, None)
        }.0, 0);
        assert_eq!(read(), state);
    };
    let mut backends = win::backends(Some(target), true).unwrap();
    let ax = backends.ax.as_mut();
    let press = |ax: &mut dyn Accessibility, expected| {
        let tree = ax.tree(target, window.rect, [440, 200]).unwrap();
        let (table, _) = privacy::element_table(&tree, target, [440, 200]);
        let entry = table.iter().find(|entry| entry.title.as_deref() == Some("Disposable checkbox")
            || entry.label.as_deref() == Some("Disposable checkbox")).expect("checkbox absent");
        assert_eq!(ax.act(target, entry, &AxAction::Press).unwrap(), "ax-press");
        assert_eq!(read(), expected);
    };
    let undo = |ax: &mut dyn Accessibility, expected| {
        assert_eq!(ax.background_text(target, BackgroundText::Undo).unwrap().unwrap(), "ax-undo-toggle");
        assert_eq!(read(), expected);
    };
    assert_eq!(read(), 0);
    press(ax, 1);
    press(ax, 0);
    undo(ax, 1);
    undo(ax, 0);
    assert!(ax.background_text(target, BackgroundText::Undo).unwrap().is_err());
    for step in 1..=10 {
        press(ax, step % 2);
    }
    for previous in (2..=9).rev() {
        undo(ax, previous % 2);
    }
    assert!(ax.background_text(target, BackgroundText::Undo).unwrap().is_err());
    assert_eq!(read(), 0);
    press(ax, 1);
    external_set(0);
    assert!(ax.background_text(target, BackgroundText::Undo).unwrap().is_err());
    assert_eq!(read(), 0);
    press(ax, 1);
    ax.forget_background_undo();
    assert!(ax.background_text(target, BackgroundText::Undo).unwrap().is_err());
    assert_eq!(read(), 1);
    press(ax, 0);
    let tree = ax.tree(target, window.rect, [440, 200]).unwrap();
    let (table, _) = privacy::element_table(&tree, target, [440, 200]);
    let button = table.iter().find(|entry| entry.title.as_deref() == Some("Press me")).unwrap();
    assert_eq!(ax.act(target, button, &AxAction::Press).unwrap(), "ax-press");
    assert!(ax.background_text(target, BackgroundText::Undo).unwrap().is_err());
    assert_eq!(read(), 0);
    assert_eq!(unsafe { GetForegroundWindow() }, foreground);
    eprintln!("verified private checkbox toggle, 2-step undo, eight-step bound, external change refusal, Stop and unrelated action invalidation by BM_GETCHECK; foreground unchanged");
}

/// Live browser compatibility probe. Run only on a disposable Windows VM
/// desktop, with a previously nonexistent explicit profile. A prior
/// unselected-desktop attempt refused unverified replacement and could not
/// establish that the active foreground remained unchanged.
#[test]
#[ignore = "manual isolated Windows VM browser acceptance"]
fn alternate_desktop_private_browser_readback() {
    let executable = std::env::var("FREEFALL_WINDOWS_BROWSER_QA_EXE").expect("explicit test browser executable");
    let profile = PathBuf::from(std::env::var("FREEFALL_WINDOWS_BROWSER_QA_PROFILE").unwrap());
    assert!(!profile.exists(), "browser QA requires a new disposable profile");
    std::fs::create_dir(&profile).unwrap();
    win::init().unwrap();
    let _bootstrap = fixture_with_args(&["--background-fixture", "--fixture-position=1800,900"]);
    let fixture = profile.join("fixture.html");
    std::fs::write(&fixture, r#"<!doctype html>
<html><head><title>WinFall local browser fixture</title></head>
<body><label>QA editable field <input aria-label="QA editable field" value="original"></label>
<script>document.querySelector('input').addEventListener('input', event => {
  document.title = 'WinFall QA value ' + event.target.value;
});</script></body></html>"#).unwrap();
    let url = format!("file:///{}", fixture.to_string_lossy().replace('\\', "/"));
    let browser = Proc(Command::new(PathBuf::from(executable))
        .arg(format!("--user-data-dir={}", profile.display()))
        .arg(format!("--app={url}"))
        .args(["--no-first-run", "--no-default-browser-check", "--disable-sync",
            "--disable-background-networking", "--disable-component-update",
            "--host-resolver-rules=MAP * ~NOTFOUND", "--force-renderer-accessibility"])
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
        .spawn().expect("launch isolated browser"));
    let pid = browser.0.id();
    let deadline = Instant::now() + Duration::from_secs(15);
    let mut ax = win::ax::WinAx::new(true).unwrap();
    let (target, region, entry) = loop {
        let windows = win::probe::windows();
        let matches: Vec<_> = windows.iter().filter(|(_, window)| window.on_screen && window.owner.pid == pid).collect();
        if matches.len() == 1 {
            let target = matches[0].1.owner;
            let region = matches[0].1.rect;
            if let Ok(tree) = ax.tree(target, region, [1280, 800]) {
                let (table, _) = privacy::element_table(&tree, target, [1280, 800]);
                if let Some(entry) = table.into_iter().find(|entry| {
                    entry.value.as_deref() == Some("original")
                        && (entry.title.as_deref() == Some("QA editable field") || entry.label.as_deref() == Some("QA editable field"))
                }) {
                    break (target, region, entry);
                }
            }
        }
        assert!(Instant::now() < deadline, "isolated browser did not expose an eligible uniquely owned local fixture input");
        std::thread::sleep(Duration::from_millis(200));
    };
    assert_eq!(target.pid, pid);
    assert_eq!(ax.act(target, &entry, &AxAction::Insert(" QA".into())).unwrap(), "ax-value");
    let mut independent = win::ax::WinAx::new(true).unwrap();
    let tree = independent.tree(target, region, [1280, 800]).unwrap();
    let (table, _) = privacy::element_table(&tree, target, [1280, 800]);
    assert!(table.iter().any(|entry| entry.value.as_deref() == Some("original QA")
        && (entry.title.as_deref() == Some("QA editable field") || entry.label.as_deref() == Some("QA editable field"))));
    eprintln!("isolated browser actual local HTML input mutation independently read back from a new UIA tree");
}
