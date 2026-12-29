// Season 1 (1.8.1) in the Retrora app: the browser version's engine, compiled natively (ios/engine, over xbox/engine), drawing the
// real island with Metal into this screen. The app runs its frames from a display link, draws the HUD from the engine's `hud`
// state, and turns touches into the browser version's touch controls (webport/index.html): a move stick on the left, drag to
// look, and buttons that send the same keys. A connected controller (GameController) works as the browser's Gamepad API layout.
import AVFoundation
import SwiftUI
import UIKit
import GameController

// MARK: - The engine's C calls, found at run time (the app builds and runs without them; Play says so).

private let RTLD_DEFAULT = UnsafeMutableRawPointer(bitPattern: -2)
private func sym<T>(_ name: String, _: T.Type) -> T? { dlsym(RTLD_DEFAULT, name).map { unsafeBitCast($0, to: T.self) } }

private typealias StartFn = @convention(c) (UnsafeMutableRawPointer, UInt32, UInt32, UnsafePointer<CChar>, UnsafePointer<CChar>, UnsafeMutablePointer<CChar>, UInt32) -> Int32
private typealias FrameFn = @convention(c) (Double, UnsafePointer<Float>?, UnsafePointer<Float>?) -> Int32
private typealias QueryFn = @convention(c) (UnsafePointer<CChar>, UnsafeMutablePointer<CChar>?, UInt32) -> UInt32
private typealias CommandFn = @convention(c) (UnsafePointer<CChar>, UnsafeMutablePointer<CChar>?, UInt32) -> Int32
private typealias SizeFn = @convention(c) (UInt32, UInt32) -> Void
private typealias VoidFn = @convention(c) () -> Void
private typealias PairFn = @convention(c) (Float, Float) -> Void
private typealias KeyFn = @convention(c) (UnsafePointer<CChar>, Bool) -> Void
private typealias IntFn = @convention(c) (Int32) -> Void
private typealias BoolFn = @convention(c) (Bool) -> Void
private typealias FloatFn = @convention(c) (Float) -> Void

/// True when this Retrora build has the Season 1 engine in it.
func season1EngineLinked() -> Bool { dlsym(RTLD_DEFAULT, "retrora_ios_start") != nil }

/// The engine, one per game screen.
final class Season1Engine: ObservableObject {
    enum Phase: Equatable { case starting, loading, lobby, match, failed(String) }
    @Published var phase: Phase = .starting
    @Published var hud: [String: Any] = [:]
    @Published var notice = ""

    private var link: CADisplayLink?
    private var last: CFTimeInterval = 0
    private var hudClock = 0.0
    private weak var layer: CAMetalLayer?
    private let token: String?
    private let name: String
    private let refreshToken: (() async -> String?)?
    private let audio = Season1Audio()
    private var joiningOnline = false
    private var paused = false

    init(token: String?, name: String, refreshToken: (() async -> String?)? = nil) {
        self.token = token
        self.name = name
        self.refreshToken = refreshToken
    }

    func start(layer: CAMetalLayer, pixels: CGSize) {
        guard phase == .starting else { return }
        guard let start = sym("retrora_ios_start", StartFn.self) else { phase = .failed("This Retrora build does not include Season 1. Update Retrora."); return }
        self.layer = layer
        let settings = "{\"name\":\(jsonString(name)),\"content_build\":\"1.8.1\",\"sensitivity\":1.0,\"view_distance\":50000}"
        var error = [CChar](repeating: 0, count: 512)
        let code = paksDirectory().path.withCString { dir in
            settings.withCString { s in start(Unmanaged.passUnretained(layer).toOpaque(), UInt32(pixels.width), UInt32(pixels.height), dir, s, &error, UInt32(error.count)) }
        }
        if code != 0 { phase = .failed(String(cString: error)); return }
        phase = .loading
        let link = CADisplayLink(target: self, selector: #selector(tick))
        link.preferredFrameRateRange = CAFrameRateRange(minimum: 30, maximum: 60, preferred: 60)
        link.add(to: .main, forMode: .common)
        self.link = link
    }

    func resize(_ pixels: CGSize) { sym("retrora_engine_resize", SizeFn.self)?(UInt32(max(1, pixels.width)), UInt32(max(1, pixels.height))) }

    @objc private func tick(_ link: CADisplayLink) {
        if paused { last = 0; return }
        let dt = last == 0 ? 1.0 / 60.0 : min(0.25, link.timestamp - last)
        last = link.timestamp
        guard let frame = sym("retrora_engine_frame", FrameFn.self) else { return }
        let (axes, buttons) = Season1Engine.controller()
        let state: Int32 = axes.withUnsafeBufferPointer { a in buttons.withUnsafeBufferPointer { b in frame(dt, a.baseAddress, b.baseAddress) } }
        let next: Phase = switch state { case 0: .loading; case 1: .lobby; case 2: .match; default: .failed(query("error").isEmpty ? "The game stopped." : query("error")) }
        if next != phase { phase = next }
        if case .failed = next { stop(); return }
        audio.drain(query("audio"))
        if next != .match { joiningOnline = false }
        hudClock += dt
        if hudClock > 0.1 {   // ten HUD updates a second is plenty for numbers and bars
            hudClock = 0
            hud = (try? JSONSerialization.jsonObject(with: Data(query("hud").utf8))) as? [String: Any] ?? [:]
            if phase == .loading { notice = query("loading") }
            if joiningOnline {
                let raw = query("online")
                if let obj = (try? JSONSerialization.jsonObject(with: Data(raw.utf8))) as? [String: Any] {
                    if (obj["welcomed"] as? Bool) == true {
                        joiningOnline = false
                        _ = command("{\"cmd\":\"lobby\",\"on\":false}")
                    } else if (obj["state"] as? String) == "closed" {
                        joiningOnline = false
                        let why = (obj["error"] as? String) ?? "Disconnected from match server."
                        notice = why
                        leave()
                    }
                }
            }
        }
    }

    func setPaused(_ p: Bool) {
        paused = p
        link?.isPaused = p
        audio.setPaused(p)
        if p { last = 0 }
    }

    func query(_ what: String) -> String {
        guard let q = sym("retrora_engine_query", QueryFn.self) else { return "" }
        return what.withCString { w in
            let need = q(w, nil, 0)
            var buffer = [CChar](repeating: 0, count: Int(need) + 1)
            _ = q(w, &buffer, UInt32(buffer.count))
            return String(cString: buffer)
        }
    }

    @discardableResult
    func command(_ json: String) -> String? {
        guard let c = sym("retrora_engine_command", CommandFn.self) else { return "the game is not running" }
        var out = [CChar](repeating: 0, count: 512)
        let code = json.withCString { c($0, &out, UInt32(out.count)) }
        return code == 0 ? nil : String(cString: out)
    }

    func playSolo(bots: Int) { if let e = command("{\"cmd\":\"solo\",\"bots\":\(bots),\"seed\":\(Int.random(in: 1...999_999))}") { notice = e } }
    func playOnline() {
        Task { @MainActor in
            var activeToken = token
            if let refreshToken, let fresh = await refreshToken() { activeToken = fresh }
            guard let activeToken, !activeToken.isEmpty else {
                notice = "Sign in on the Account page to play online."
                return
            }
            if let e = command("{\"cmd\":\"online\",\"token\":\(jsonString(activeToken)),\"mode\":\"solo\",\"fill\":true}") {
                joiningOnline = false
                notice = e
            } else {
                joiningOnline = true
                notice = "Joining the match"
            }
        }
    }
    func leave() { joiningOnline = false; command("{\"cmd\":\"leave\"}") }

    func stop() {
        audio.stop()
        link?.invalidate(); link = nil
        sym("retrora_engine_stop", VoidFn.self)?()
    }

    // MARK: touch controls -> the engine (the browser version's touch calls)

    func stick(_ x: Float, _ y: Float) { sym("retrora_ios_stick", PairFn.self)?(x, y) }
    func look(_ dx: Float, _ dy: Float) { sym("retrora_ios_look", PairFn.self)?(dx, dy) }
    func key(_ code: String, _ down: Bool) { code.withCString { sym("retrora_ios_key", KeyFn.self)?($0, down) } }
    func tap(_ code: String) { key(code, true); key(code, false) }
    func fire(_ state: Int32) { sym("retrora_ios_fire", IntFn.self)?(state) }
    func aim(_ on: Bool) { sym("retrora_ios_aim", BoolFn.self)?(on) }
    func lift(_ v: Float) { sym("retrora_ios_lift", FloatFn.self)?(v) }

    /// A connected controller in the browser Gamepad API's standard layout (4 axes, 17 buttons), or zeros.
    static func controller() -> ([Float], [Float]) {
        var axes = [Float](repeating: 0, count: 4), b = [Float](repeating: 0, count: 17)
        guard let pad = GCController.current?.extendedGamepad ?? GCController.controllers().first?.extendedGamepad else { return (axes, b) }
        axes = [pad.leftThumbstick.xAxis.value, -pad.leftThumbstick.yAxis.value, pad.rightThumbstick.xAxis.value, -pad.rightThumbstick.yAxis.value]
        let v = { (p: GCControllerButtonInput?) -> Float in p?.value ?? 0 }
        b = [v(pad.buttonA), v(pad.buttonB), v(pad.buttonX), v(pad.buttonY), v(pad.leftShoulder), v(pad.rightShoulder),
             v(pad.leftTrigger), v(pad.rightTrigger), v(pad.buttonOptions), v(pad.buttonMenu), v(pad.leftThumbstickButton), v(pad.rightThumbstickButton),
             v(pad.dpad.up), v(pad.dpad.down), v(pad.dpad.left), v(pad.dpad.right), v(pad.buttonHome)]
        return (axes, b)
    }
}

private final class Season1Audio {
    private var cache: [String: Data] = [:]
    private var loopPlayer: AVAudioPlayer?
    private var active: [AVAudioPlayer] = []

    init() {
        try? AVAudioSession.sharedInstance().setCategory(.ambient, options: [.mixWithOthers])
        try? AVAudioSession.sharedInstance().setActive(true)
    }

    private func data(for cue: String) -> Data? {
        if let d = cache[cue] { return d }
        let url = Bundle.main.url(forResource: cue, withExtension: "m4a")
            ?? Bundle.main.url(forResource: cue, withExtension: "m4a", subdirectory: "Audio")
        guard let url, let d = try? Data(contentsOf: url) else { return nil }
        cache[cue] = d
        return d
    }

    func drain(_ json: String) {
        guard json.count > 2,
              let cues = (try? JSONSerialization.jsonObject(with: Data(json.utf8))) as? [String] else { return }
        for cue in cues {
            if cue == "loop:stop" {
                loopPlayer?.stop()
                loopPlayer = nil
            } else if cue.hasPrefix("loop:") {
                let name = String(cue.dropFirst(5))
                loopPlayer?.stop()
                if let d = data(for: name), let p = try? AVAudioPlayer(data: d) {
                    p.numberOfLoops = -1
                    p.volume = name == "lobby" ? 0.28 : 0.35
                    p.play()
                    loopPlayer = p
                }
            } else if let d = data(for: cue), let p = try? AVAudioPlayer(data: d) {
                active.removeAll { !$0.isPlaying }
                if active.count >= 16 { active.removeFirst().stop() }
                p.volume = (cue == "footstep" || cue == "storm") ? 0.22 : 0.45
                p.play()
                active.append(p)
            }
        }
    }

    func setPaused(_ paused: Bool) {
        if paused { loopPlayer?.pause() } else { loopPlayer?.play() }
    }

    func stop() {
        loopPlayer?.stop()
        loopPlayer = nil
        active.forEach { $0.stop() }
        active.removeAll()
    }
}

private func jsonString(_ s: String) -> String {
    (try? String(data: JSONSerialization.data(withJSONObject: [s]), encoding: .utf8)).map { String($0.dropFirst().dropLast()) } ?? "\"\""
}

// MARK: - The Metal view the engine draws into

final class MetalHostView: UIView {
    override class var layerClass: AnyClass { CAMetalLayer.self }
    var metalLayer: CAMetalLayer { layer as! CAMetalLayer }
    var onLayout: ((CAMetalLayer, CGSize) -> Void)?
    override func layoutSubviews() {
        super.layoutSubviews()
        let scale = window?.screen.scale ?? UIScreen.main.scale
        metalLayer.contentsScale = scale
        let pixels = CGSize(width: bounds.width * scale, height: bounds.height * scale)
        if pixels.width > 0 && pixels.height > 0 { onLayout?(metalLayer, pixels) }
    }
}

struct MetalView: UIViewRepresentable {
    let engine: Season1Engine
    func makeUIView(context: Context) -> MetalHostView {
        let v = MetalHostView()
        v.isMultipleTouchEnabled = true
        v.onLayout = { [weak engine] layer, pixels in
            guard let engine else { return }
            if engine.phase == .starting { engine.start(layer: layer, pixels: pixels) } else { engine.resize(pixels) }
        }
        return v
    }
    func updateUIView(_ uiView: MetalHostView, context: Context) {}
}

// MARK: - The game screen

struct Season1View: View {
    @StateObject private var engine: Season1Engine
    @Environment(\.scenePhase) private var scenePhase
    let close: () -> Void

    init(token: String?, name: String, refreshToken: (() async -> String?)? = nil, close: @escaping () -> Void) {
        _engine = StateObject(wrappedValue: Season1Engine(token: token, name: name, refreshToken: refreshToken))
        self.close = close
    }

    var body: some View {
        ZStack {
            Color.black.ignoresSafeArea()
            MetalView(engine: engine).ignoresSafeArea()
            switch engine.phase {
            case .starting, .loading:
                VStack(spacing: 10) {
                    ProgressView().tint(.white)
                    Text(engine.notice.isEmpty ? "Loading the island" : engine.notice).font(.footnote).foregroundColor(.white.opacity(0.8))
                }
            case .lobby:
                LobbyMenu(engine: engine, close: quit)
            case .match:
                TouchControls(engine: engine)
                MatchHUD(engine: engine)
                Circle().fill(.white.opacity(0.85)).frame(width: 4, height: 4).allowsHitTesting(false)
            case .failed(let why):
                VStack(spacing: 14) {
                    Text("Season 1 stopped").font(.title2.bold()).foregroundColor(.white)
                    Text(why).font(.footnote).foregroundColor(.white.opacity(0.8)).multilineTextAlignment(.center).frame(maxWidth: 520)
                    Button("Back to Retrora", action: quit).buttonStyle(.borderedProminent)
                }.padding(24).background(.black.opacity(0.6), in: RoundedRectangle(cornerRadius: 12))
            }
        }
        .statusBarHidden()
        .persistentSystemOverlays(.hidden)
        .onChange(of: scenePhase) { phase in engine.setPaused(phase != .active) }
        .onAppear {
            UIApplication.shared.isIdleTimerDisabled = true
            (UIApplication.shared.connectedScenes.first as? UIWindowScene)?.requestGeometryUpdate(.iOS(interfaceOrientations: .landscape)) { _ in }
        }
        .onDisappear { UIApplication.shared.isIdleTimerDisabled = false; engine.stop() }
    }

    private func quit() { engine.stop(); close() }
}

private struct LobbyMenu: View {
    @ObservedObject var engine: Season1Engine
    let close: () -> Void
    @State private var bots = 49.0
    var body: some View {
        HStack {
            VStack(alignment: .leading, spacing: 12) {
                Text("SEASON 1").font(.system(size: 30, weight: .heavy)).foregroundColor(.white)
                Text("1.8.1 · the original island").font(.footnote).foregroundColor(.white.opacity(0.75))
                Button { engine.playSolo(bots: Int(bots)) } label: { Text("Play Solo with \(Int(bots)) bots").frame(minWidth: 220) }.buttonStyle(.borderedProminent)
                Slider(value: $bots, in: 1...99, step: 1).frame(width: 220).tint(.white)
                Button { engine.playOnline() } label: { Text("Play Online").frame(minWidth: 220) }.buttonStyle(.borderedProminent).tint(.purple)
                Button("Back to Retrora", action: close).buttonStyle(.bordered).tint(.white)
                if !engine.notice.isEmpty { Text(engine.notice).font(.caption).foregroundColor(.yellow).frame(maxWidth: 260, alignment: .leading) }
            }
            .padding(22).background(.black.opacity(0.55), in: RoundedRectangle(cornerRadius: 14))
            Spacer()
        }.padding(.leading, 28)
    }
}

private struct MatchHUD: View {
    @ObservedObject var engine: Season1Engine
    var body: some View {
        let h = engine.hud
        let num = { (k: String) -> Double in (h[k] as? NSNumber)?.doubleValue ?? 0 }
        VStack {
            HStack(alignment: .top) {
                Button { engine.leave() } label: { Text("LEAVE").font(.caption.bold()).padding(.horizontal, 10).padding(.vertical, 6) }
                    .foregroundColor(.white).background(.black.opacity(0.45), in: Capsule())
                Spacer()
                VStack(alignment: .trailing, spacing: 2) {
                    Text("\(Int(num("players_left"))) LEFT   \(Int(num("kills"))) KILLS").font(.caption.bold()).foregroundColor(.white)
                    if let prompt = h["prompt"] as? String, !prompt.isEmpty { Text(prompt).font(.caption).foregroundColor(.white.opacity(0.85)) }
                }
            }
            Spacer()
            if let ended = h["ended"] as? [String: Any] {
                VStack(spacing: 10) {
                    Text((ended["won"] as? Bool) == true ? "#1 VICTORY ROYALE" : "ELIMINATED").font(.system(size: 30, weight: .heavy)).foregroundColor(.white)
                    Text("Place \((ended["place"] as? NSNumber)?.intValue ?? 0) · \((ended["kills"] as? NSNumber)?.intValue ?? 0) kills").foregroundColor(.white.opacity(0.85))
                    Button("Back to the lobby") { engine.leave() }.buttonStyle(.borderedProminent)
                }.padding(20).background(.black.opacity(0.6), in: RoundedRectangle(cornerRadius: 12))
                Spacer()
            }
            HStack(alignment: .bottom) {
                VStack(alignment: .leading, spacing: 4) {
                    Bar(value: num("shield"), max: max(1, num("max_shield")), color: .cyan)
                    Bar(value: num("health"), max: max(1, num("max_health")), color: .green)
                }.frame(width: 220)
                Spacer()
                VStack(alignment: .trailing, spacing: 4) {
                    if let weapon = h["weapon"] as? String {
                        let loaded = (h["loaded"] as? NSNumber).map { "\($0.intValue)" } ?? ""
                        let reserve = (h["reserve"] as? NSNumber).map { " / \($0.intValue)" } ?? ""
                        Text("\(weapon)  \(loaded)\(reserve)").font(.caption.bold()).foregroundColor(.white)
                    }
                    Quickbar(engine: engine)
                }
            }
        }
        .padding(.horizontal, 18).padding(.vertical, 10)
    }
}

private struct Bar: View {
    let value: Double, max: Double, color: Color
    var body: some View {
        ZStack(alignment: .leading) {
            Capsule().fill(.black.opacity(0.45))
            Capsule().fill(color).frame(width: 220 * CGFloat(min(1, value / max)))
            Text("\(Int(value))").font(.caption2.bold()).foregroundColor(.white).padding(.leading, 8)
        }.frame(height: 14)
    }
}

/// The quickbar: tap a slot to switch (pickaxe = F, weapon slot n = Digit n, as on the keyboard).
private struct Quickbar: View {
    @ObservedObject var engine: Season1Engine
    var body: some View {
        let slots = engine.hud["slots"] as? [[String: Any]] ?? []
        let selected = (engine.hud["slot"] as? NSNumber)?.intValue ?? 0
        HStack(spacing: 4) {
            ForEach(Array(slots.enumerated()), id: \.offset) { i, slot in
                let name = slot["name"] as? String
                Text(name.map { String($0.prefix(6)) } ?? "")
                    .font(.system(size: 9, weight: .bold)).foregroundColor(.white).lineLimit(1)
                    .frame(width: 46, height: 40)
                    .background(i == selected ? Color.white.opacity(0.35) : Color.black.opacity(0.45), in: RoundedRectangle(cornerRadius: 5))
                    .overlay(RoundedRectangle(cornerRadius: 5).stroke(i == selected ? Color.white : Color.clear, lineWidth: 2))
                    .onTapGesture { engine.tap(i == 0 ? "KeyF" : "Digit\(i)") }
            }
        }
    }
}

/// The browser version's touch controls: move stick on the left half, drag to look on the right, and the action buttons.
private struct TouchControls: View {
    @ObservedObject var engine: Season1Engine
    @State private var stickOrigin: CGPoint?
    @State private var stickKnob: CGPoint?
    @State private var lookLast: CGPoint?
    @State private var crouch = false
    @State private var sprint = false
    private let range: CGFloat = 60

    var body: some View {
        GeometryReader { geo in
            ZStack {
                HStack(spacing: 0) {
                    Color.clear.contentShape(Rectangle()).gesture(DragGesture(minimumDistance: 0).onChanged { g in
                        let o = stickOrigin ?? g.startLocation
                        stickOrigin = o
                        var d = CGPoint(x: g.location.x - o.x, y: g.location.y - o.y)
                        let len = hypot(d.x, d.y)
                        if len > range { d = CGPoint(x: d.x * range / len, y: d.y * range / len) }
                        stickKnob = CGPoint(x: o.x + d.x, y: o.y + d.y)
                        engine.stick(Float(d.x / range), Float(d.y / range))
                    }.onEnded { _ in stickOrigin = nil; stickKnob = nil; engine.stick(0, 0) })
                    Color.clear.contentShape(Rectangle()).gesture(DragGesture(minimumDistance: 0).onChanged { g in
                        if let l = lookLast { engine.look(Float((g.location.x - l.x) * 1.4), Float((g.location.y - l.y) * 1.4)) }
                        lookLast = g.location
                    }.onEnded { _ in lookLast = nil })
                }
                if let o = stickOrigin {
                    Circle().stroke(.white.opacity(0.5), lineWidth: 2).frame(width: range * 2, height: range * 2).position(o).allowsHitTesting(false)
                    Circle().fill(.white.opacity(0.5)).frame(width: 46, height: 46).position(stickKnob ?? o).allowsHitTesting(false)
                }
                let u = geo.size.height / 100
                let w = geo.size.width, h = geo.size.height
                HoldButton("FIRE", size: 19 * u) { engine.fire($0 ? 1 : 0) } cancel: { engine.fire(2) }.position(x: w - 22 * u, y: h - 52 * u)
                HoldButton("AIM", size: 11 * u) { engine.aim($0) }.position(x: w - 40 * u, y: h - 66 * u)
                HoldButton("JUMP", size: 13 * u) { down in if down { crouch = false; engine.key("ControlLeft", false) }; engine.key("Space", down) }.position(x: w - 10 * u, y: h - 34 * u)
                HoldButton("USE", size: 10 * u) { engine.key("KeyE", $0) }.position(x: w - 40 * u, y: h - 44 * u)
                HoldButton("RELOAD", size: 10 * u) { engine.key("KeyR", $0) }.position(x: w - 56 * u, y: h - 56 * u)
                ToggleButton("CROUCH", on: $crouch, size: 10 * u) { on in if on { sprint = false; engine.key("ShiftLeft", false) }; engine.key("ControlLeft", on) }.position(x: w - 30 * u, y: h - 32 * u)
                ToggleButton("SPRINT", on: $sprint, size: 10 * u) { on in if on { crouch = false; engine.key("ControlLeft", false) }; engine.key("ShiftLeft", on) }.position(x: 12 * u, y: h - 46 * u)
                TapButton("BUILD", size: 10 * u) { engine.tap((engine.hud["editing"] as? Bool) == true ? "Backspace" : "KeyQ") }.position(x: w - 10 * u, y: h - 72 * u)
                TapButton("EDIT", size: 9 * u) { engine.tap("KeyG") }.position(x: w - 10 * u, y: h - 86 * u)
                if engine.hud["building"] is [String: Any] {
                    HStack(spacing: 6) {
                        ForEach(Array(["WALL", "FLOOR", "STAIR", "ROOF"].enumerated()), id: \.offset) { i, label in
                            TapButton(label, size: 9 * u) { engine.tap("F\(i + 1)") }
                        }
                        TapButton("MAT", size: 9 * u) { engine.tap("CycleMaterial") }
                    }.position(x: w / 2, y: 14 * u)
                }
                if let phase = engine.hud["phase"] as? String, phase != "ground" {
                    VStack(spacing: 6) {
                        HoldButton("UP", size: 9 * u) { engine.lift($0 ? 1 : 0) }
                        HoldButton("DOWN", size: 9 * u) { engine.lift($0 ? -1 : 0) }
                    }.position(x: 10 * u, y: h * 0.42)
                }
            }
        }
        .ignoresSafeArea()
        .onDisappear { engine.stick(0, 0); engine.fire(2); engine.aim(false); engine.lift(0) }
    }
}

private struct HoldButton: View {
    let label: String, size: CGFloat, change: (Bool) -> Void, cancel: (() -> Void)?
    @State private var held = false
    init(_ label: String, size: CGFloat, change: @escaping (Bool) -> Void, cancel: (() -> Void)? = nil) { self.label = label; self.size = size; self.change = change; self.cancel = cancel }
    var body: some View {
        Text(label).font(.system(size: max(9, size * 0.22), weight: .bold)).foregroundColor(.white)
            .frame(width: size, height: size)
            .background(Circle().fill(.black.opacity(held ? 0.6 : 0.35)))
            .overlay(Circle().stroke(.white.opacity(0.5), lineWidth: 1.5))
            .contentShape(Circle())
            .gesture(DragGesture(minimumDistance: 0)
                .onChanged { g in
                    let inside = hypot(g.location.x - size / 2, g.location.y - size / 2) <= size * 0.75
                    if !held && inside { held = true; change(true) }
                    else if held && !inside { held = false; if let cancel { cancel() } else { change(false) } }
                }
                .onEnded { _ in if held { held = false; change(false) } })
    }
}

private struct ToggleButton: View {
    let label: String
    @Binding var on: Bool
    let size: CGFloat, change: (Bool) -> Void
    init(_ label: String, on: Binding<Bool>, size: CGFloat, change: @escaping (Bool) -> Void) { self.label = label; _on = on; self.size = size; self.change = change }
    var body: some View {
        Text(label).font(.system(size: max(9, size * 0.2), weight: .bold)).foregroundColor(.white)
            .frame(width: size, height: size)
            .background(Circle().fill(on ? Color.white.opacity(0.45) : Color.black.opacity(0.35)))
            .overlay(Circle().stroke(.white.opacity(0.5), lineWidth: 1.5))
            .contentShape(Circle())
            .onTapGesture { on.toggle(); change(on) }
    }
}

private struct TapButton: View {
    let label: String, size: CGFloat, action: () -> Void
    init(_ label: String, size: CGFloat, action: @escaping () -> Void) { self.label = label; self.size = size; self.action = action }
    var body: some View {
        Text(label).font(.system(size: max(9, size * 0.22), weight: .bold)).foregroundColor(.white)
            .frame(width: size * 1.3, height: size)
            .background(RoundedRectangle(cornerRadius: 8).fill(.black.opacity(0.4)))
            .overlay(RoundedRectangle(cornerRadius: 8).stroke(.white.opacity(0.5), lineWidth: 1.5))
            .contentShape(Rectangle())
            .onTapGesture(perform: action)
    }
}
