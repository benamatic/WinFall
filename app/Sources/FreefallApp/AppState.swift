import AppKit
import AVFoundation
import Combine
import FreefallClient
import FreefallCore
import Security

/// One executed line and its six clocks (ms), for the popover and History.
struct Step: Identifiable, Codable, Equatable {
    enum Status: String, Codable { case done, active, waiting, todo, failed }
    var id: String  // cmd_id
    var line: String
    var text: String  // plain words: "Typed \"Jev\""
    var status: Status
    var ok = true
    var via = ""
    var see: Double?, send: Double?, think: Double?, act: Double?, app: Double?, check: Double?
    var waitedMs: Double?  // confirmation wait inside Act
    var totalMs: Double { [see, send, think, act, app, check].compactMap { $0 }.reduce(0, +) }
}

struct TaskRecord: Identifiable, Codable, Equatable {
    var id: String
    var title: String
    var state: String  // active | queued | done | stopped
    var started: Date
    var ended: Date?
    var mode: String
    var notes: [String] = []
    var steps: [Step] = []
    var duration: Double { (ended ?? Date()).timeIntervalSince(started) }
    var landed: Bool { state == "done" }
}

enum ConnectionStatus: Equatable { case off, connecting, connected, unreachable(String) }

/// App-wide state. Settings persist in UserDefaults, history in Application
/// Support, API keys in the Keychain (never in files).
final class AppState: ObservableObject {
    static let shared = AppState()

    @Published var mode: InputMode { didSet { defaults.set(mode.rawValue, forKey: "mode") } }
    @Published var brainURL: String { didSet { defaults.set(brainURL, forKey: "brainURL") } }
    @Published var provider: String { didSet { defaults.set(provider, forKey: "provider") } }
    @Published var model: String { didSet { defaults.set(model, forKey: "model") } }
    @Published var driveConsent: Bool { didSet { defaults.set(driveConsent, forKey: "driveConsent"); if !driveConsent && mode == .drive { mode = .background } } }
    @Published var confirmRisky: Bool { didSet { defaults.set(confirmRisky, forKey: "confirmRisky") } }
    @Published var countdown: Int { didSet { defaults.set(countdown, forKey: "countdown") } }
    @Published var showBuddy: Bool { didSet { defaults.set(showBuddy, forKey: "showBuddy"); overlay.model.visible = showBuddy } }
    @Published var followCursor: Bool { didSet { defaults.set(followCursor, forKey: "followCursor"); overlay.model.followPointer = followCursor } }
    @Published var speed: Double { didSet { defaults.set(speed, forKey: "speed") } }
    @Published var letModelSeeFreefall: Bool { didSet { defaults.set(letModelSeeFreefall, forKey: "seeFreefall") } }
    @Published var onboarded: Bool { didSet { defaults.set(onboarded, forKey: "onboarded") } }

    @Published var status: ConnectionStatus = .off
    @Published var label: BuddyState = .idle
    @Published var tasks: [TaskRecord] = []
    @Published var draft = ""
    @Published var listening = false

    let defaults = UserDefaults.standard
    let overlay = OverlayController()
    var session: ClientSession?
    let mic = MicStreamer()
    var audioSeq: UInt32 = 0
    var confirmStarted: [String: Date] = [:]

    init() {
        let d = UserDefaults.standard
        mode = InputMode(rawValue: d.string(forKey: "mode") ?? "") ?? .background
        brainURL = d.string(forKey: "brainURL") ?? Freefall.defaultBrainURL
        provider = d.string(forKey: "provider") ?? "OpenAI"
        model = d.string(forKey: "model") ?? "gpt-6-luna"
        driveConsent = d.bool(forKey: "driveConsent")
        confirmRisky = d.object(forKey: "confirmRisky") as? Bool ?? true
        countdown = d.object(forKey: "countdown") as? Int ?? 3
        showBuddy = d.object(forKey: "showBuddy") as? Bool ?? true
        followCursor = d.object(forKey: "followCursor") as? Bool ?? true
        speed = d.object(forKey: "speed") as? Double ?? 0.5
        letModelSeeFreefall = d.bool(forKey: "seeFreefall")
        onboarded = d.bool(forKey: "onboarded")
        tasks = HistoryStore.load()
    }

    var current: TaskRecord? { tasks.first { $0.state == "active" } }
    var recent: [TaskRecord] { Array(tasks.filter { $0.state != "active" }.prefix(3)) }

    // MARK: - Session

    func connect() {
        session?.close()
        var cfg = SessionConfig()
        if let u = URL(string: brainURL) { cfg.brainURL = u }
        cfg.mode = mode == .drive && !driveConsent ? .background : mode
        cfg.driveConsent = driveConsent
        cfg.capture.includeOwnWindows = letModelSeeFreefall
        overlay.setVisibleToCapture(letModelSeeFreefall)
        let s = ClientSession(config: cfg, overlay: overlay)
        s.events.connected = { [weak self] _ in self?.status = .connected }
        s.events.disconnected = { [weak self] why in self?.status = .unreachable(why) }
        s.events.label = { [weak self] l in self?.label = BuddyState(label: l.label) }
        s.events.task = { [weak self] t in self?.taskUpdated(t) }
        s.events.commandDone = { [weak self] c, out in self?.commandDone(c, out) }
        s.events.clock = { [weak self] c in self?.clock(c) }
        s.events.log = { NSLog("Freefall: %@", $0) }
        status = .connecting
        session = s
        s.start()
    }

    func ask(_ text: String) {
        let t = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !t.isEmpty else { return }
        if session == nil || status != .connected { connect() }
        DispatchQueue.main.asyncAfter(deadline: .now() + (status == .connected ? 0 : 1.2)) { self.session?.sendText(t) }
        draft = ""
    }

    func stop() { session?.userStop() }

    /// Push to talk: hold ⌃Space.
    func startListening() {
        guard !listening else { return }
        if session == nil { connect() }
        mic.onLevel = { [weak self] lv in DispatchQueue.main.async { self?.overlay.model.setMicLevel(lv) } }
        mic.onChunk = { [weak self] c in
            guard let self else { return }
            self.audioSeq &+= 1
            self.session?.sendAudio(c, seq: self.audioSeq)
        }
        do {
            try mic.start()
            listening = true
            overlay.model.set(state: .listening)
        } catch {
            overlay.model.showError("Microphone unavailable")
        }
    }

    func stopListening() {
        guard listening else { return }
        mic.stop()
        listening = false
        session?.endAudio()
        overlay.model.set(state: .thinking)
    }

    // MARK: - Task bookkeeping

    func taskUpdated(_ t: TaskUpdated) {
        if let i = tasks.firstIndex(where: { $0.id == t.task_id }) {
            tasks[i].state = t.state
            tasks[i].title = t.title
            if let n = t.notes { tasks[i].notes = n }
            if t.state == "done" || t.state == "stopped" { tasks[i].ended = tasks[i].ended ?? Date() }
        } else {
            tasks.insert(TaskRecord(id: t.task_id, title: t.title, state: t.state, started: Date(), mode: mode.rawValue, notes: t.notes ?? []), at: 0)
        }
        HistoryStore.save(tasks)
    }

    func commandDone(_ c: WireCommand, _ out: ExecOutcome) {
        guard let i = tasks.firstIndex(where: { $0.state == "active" }) else { return }
        var s = Step(id: c.cmd_id, line: c.line, text: Step.words(for: c.line), status: out.ok ? .done : .failed, ok: out.ok, via: out.via)
        if let w = confirmStarted.removeValue(forKey: c.cmd_id) { s.waitedMs = Date().timeIntervalSince(w) * 1000 }
        if let j = tasks[i].steps.firstIndex(where: { $0.id == c.cmd_id }) { tasks[i].steps[j] = s } else { tasks[i].steps.append(s) }
    }

    func clock(_ c: ClockReport) {
        for i in tasks.indices {
            if let j = tasks[i].steps.firstIndex(where: { $0.id == c.cmd_id }) {
                tasks[i].steps[j].see = c.obs
                tasks[i].steps[j].send = c.net
                tasks[i].steps[j].think = c.inf
                tasks[i].steps[j].act = c.disp
                tasks[i].steps[j].app = c.app
                tasks[i].steps[j].check = c.fb
                HistoryStore.save(tasks)
                return
            }
        }
    }
}

extension Step {
    /// Plain words for a command line ("click 712 116" -> "Clicked").
    static func words(for line: String) -> String {
        guard let c = CommandParser.parse(line)?.command else { return line }
        switch c {
        case .type(let t): return "Typed \"\(t)\""
        case .click: return "Clicked"
        case .double: return "Double-clicked"
        case .press(let k): return "Pressed \(k.joined(separator: "+"))"
        case .scroll: return "Scrolled"
        case .drag: return "Dragged"
        case .move: return "Moved"
        case .wait(let ms): return "Waited \(ms) ms"
        case .say(let t): return "Said \"\(t)\""
        case .done(let t): return t.isEmpty ? "Done" : t
        case .inspect: return "Looked closer"
        default: return line
        }
    }
}

enum HistoryStore {
    static var url: URL {
        let dir = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0].appendingPathComponent("Freefall")
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        return dir.appendingPathComponent("history.json")
    }
    static func load() -> [TaskRecord] {
        guard let d = try? Data(contentsOf: url) else { return [] }
        return (try? JSONDecoder().decode([TaskRecord].self, from: d)) ?? []
    }
    static func save(_ t: [TaskRecord]) {
        if let d = try? JSONEncoder().encode(Array(t.prefix(200))) { try? d.write(to: url, options: .atomic) }
    }
}

/// API keys live in the login Keychain as generic passwords. They are never
/// read back into the UI, only "Saved in Keychain".
enum KeychainStore {
    static let service = "ai.freefall.app"

    static func save(_ value: String, account: String) -> Bool {
        delete(account: account)
        let q: [String: Any] = [kSecClass as String: kSecClassGenericPassword, kSecAttrService as String: service,
                                kSecAttrAccount as String: account, kSecValueData as String: Data(value.utf8),
                                kSecAttrAccessible as String: kSecAttrAccessibleWhenUnlocked]
        return SecItemAdd(q as CFDictionary, nil) == errSecSuccess
    }

    static func has(account: String) -> Bool {
        let q: [String: Any] = [kSecClass as String: kSecClassGenericPassword, kSecAttrService as String: service,
                                kSecAttrAccount as String: account, kSecReturnAttributes as String: true]
        return SecItemCopyMatching(q as CFDictionary, nil) == errSecSuccess
    }

    @discardableResult
    static func delete(account: String) -> Bool {
        let q: [String: Any] = [kSecClass as String: kSecClassGenericPassword, kSecAttrService as String: service,
                                kSecAttrAccount as String: account]
        return SecItemDelete(q as CFDictionary) == errSecSuccess
    }
}

/// Permission checks; none of these prompt.
final class PermissionsModel: ObservableObject {
    @Published var screen = CGPreflightScreenCaptureAccess()
    @Published var accessibility = AXIsProcessTrusted()
    @Published var microphone = AVCaptureDevice.authorizationStatus(for: .audio) == .authorized
    var timer: Timer?

    func poll() {
        timer?.invalidate()
        timer = Timer.scheduledTimer(withTimeInterval: 1, repeats: true) { [weak self] _ in self?.refresh() }
    }
    func refresh() {
        screen = CGPreflightScreenCaptureAccess()
        accessibility = AXIsProcessTrusted()
        microphone = AVCaptureDevice.authorizationStatus(for: .audio) == .authorized
    }
    static func open(_ pane: String) {
        if let u = URL(string: "x-apple.systempreferences:com.apple.preference.security?\(pane)") { NSWorkspace.shared.open(u) }
    }
}
