import Foundation
import SwiftUI
import UIKit

enum Game: String, Codable, CaseIterable { case fortnite = "Fortnite", roblox = "Roblox" }

enum Page: String, CaseIterable, Identifiable {
    case library = "My builds", browse = "Browse", account = "Account", settings = "Settings"
    var id: String { rawValue }
}

/// A downloadable build, as the Windows launcher's catalogue exports it (`retrora --export-builds ios`).
struct RemoteBuild: Codable, Identifiable, Hashable {
    let name: String
    let season: String?
    let date: String?
    let engine: String?
    let mirrors: [String]
    let source: String?
    var game: String?
    var id: String { name }

    /// "3.3" from "Fortnite+Release-3.3-CL-3944819".
    var version: String {
        let trimmed = name.replacingOccurrences(of: "++", with: "").replacingOccurrences(of: "Fortnite+Release-", with: "")
        return trimmed.components(separatedBy: "-CL").first ?? trimmed
    }
    var versionKey: [Int] { version.split(whereSeparator: { !$0.isNumber }).compactMap { Int($0) } }
    /// A build's game content (fortforge's "iOS Build Files", `<build> (game content)` in the catalogue): not a build of its own,
    /// it is added into its build's IPA when that is installed.
    var isContent: Bool { name.hasSuffix(" (game content)") }
    /// The version and changelist, which is what pairs a build with its content (the archives spell the names differently).
    var buildKey: String {
        let digits = name.components(separatedBy: "CL-").last.map { String($0.prefix { $0.isNumber }) } ?? ""
        return "\(version)-CL-\(digits)"
    }
    /// The season or era, which leads a Browse row as it does on Windows.
    var grouping: String {
        // Retrora counts 1.8.1 as Season 1 (as the Windows launcher does).
        if name == season1Name { return "Chapter 1 · Season 1" }
        if name == winterfestName { return "Winterfest 2023" }
        // From the version first: one archive labels its 3.x IPAs "Chapter 2 · Season 3".
        guard let major = versionKey.first, major < 60 else { return (season?.isEmpty == false ? season : nil) ?? "Other" }
        return Self.seasonFor(major: major, minor: versionKey.dropFirst().first ?? 0)
    }
    static func seasonFor(major: Int, minor: Int) -> String {
        switch major {
        case 0...1: return major == 1 && minor >= 8 ? "Chapter 1 · Season 2" : "Chapter 1 · Season 1"
        case 2: return "Chapter 1 · Season 2"
        case 3...10: return major == 10 ? "Chapter 1 · Season X" : "Chapter 1 · Season \(major)"
        case 11...18: return "Chapter 2 · Season \(major - 10)"
        case 19...22: return "Chapter 3 · Season \(major - 18)"
        case 23...27: return major == 27 ? "Chapter 4 · Season OG" : "Chapter 4 · Season \(major - 22)"
        case 28 where minor == 1: return "Winterfest 2023"
        case 28...32: return "Chapter 5 · Season \(major - 27)"
        default: return "Chapter 6 · Season \(max(1, major - 32))"
        }
    }
}

/// An installed build: the IPA Retrora patched to talk to its servers, and how to start it once sideloaded.
struct Build: Codable, Identifiable, Hashable {
    var label: String
    var version: String
    var game: Game
    /// The patched IPA in Documents (Files > On My iPhone > Retrora).
    var ipa: String
    var bundleId: String
    var urlScheme: String?
    var endpoint: String
    var id: String { ipa }
    var file: URL { Store.folder.appendingPathComponent(ipa) }
}

/// One download, as `download::JobView` is on Windows.
struct Job: Identifiable {
    enum State: Equatable { case downloading, paused, patching, done, failed(String), cancelled }
    let id: String
    var state: State
    var done: Int64 = 0
    var total: Int64 = 0
    var speed: Double = 0
    var mirror = 0
    var resume: Data?
    /// Downloading the build's game content (after its IPA), not the IPA.
    var content = false
}

@MainActor
final class Store: NSObject, ObservableObject, URLSessionDownloadDelegate {
    @Published var page: Page = .library
    @Published var tab: Game = .fortnite
    @Published var status = "Ready"
    @Published var session: API.Session?
    /// The first-run setup's step (setup.rs), or nil once it is finished or skipped.
    @Published var setupStep: Int?
    var setupThenBrowse = false
    /// Settings > Fortnite chosen before signing in: sent to the account at sign-in.
    var gameplayPending = false
    @Published var catalogue: [RemoteBuild] = []
    @Published var loadingCatalogue = false
    @Published var builds: [Build] = []
    @Published var jobs: [String: Job] = [:]
    @Published var gameplay = API.Gameplay()
    @Published var gameplayLoaded = false
    @Published var running = 0
    /// Season 1 (1.8.1) is on screen (Season1View).
    @Published var playingSeason1 = false
    @Published var share: URL?
    /// Versions the published list (retrora.org/downloads/compat.json, as on Windows) marks compatible on iOS.
    @Published var compatVersions: [String] = []

    /// Settings > Launcher, kept in UserDefaults.
    @Published var afterPlay = UserDefaults.standard.string(forKey: "afterPlay") ?? "stay" { didSet { UserDefaults.standard.set(afterPlay, forKey: "afterPlay") } }

    private var tasks: [String: URLSessionDownloadTask] = [:]
    private var started: [String: (Date, Int64)] = [:]
    /// A build's IPA, kept while its game content downloads (both go into the app together).
    private var pendingIPA: [String: URL] = [:]
    /// Downloads already retried once on the same mirror (a host that drops the connection gets one more try before the next).
    private var retried: Set<String> = []
    /// How often each download has been resumed after a drop.
    private var resumes: [String: Int] = [:]
    /// A content download's task is named `content:<build id>`.
    nonisolated static let contentPrefix = "content:"
    private var heartbeat: Task<Void, Never>?
    private lazy var downloads = URLSession(configuration: .default, delegate: self, delegateQueue: nil)

    nonisolated static var folder: URL { FileManager.default.urls(for: .documentDirectory, in: .userDomainMask)[0] }
    static let catalogueURL = URL(string: "https://retrora.org/downloads/catalogue/ios.json")!

    override init() {
        super.init()
        if let data = UserDefaults.standard.data(forKey: "session"), let saved = try? JSONDecoder().decode(API.Session.self, from: data) {
            session = saved
        }
        if let data = try? Data(contentsOf: Store.folder.appendingPathComponent("library.json")),
           let saved = try? JSONDecoder().decode([Build].self, from: data) {
            builds = saved.filter { $0.endpoint == "winterfest-web" || FileManager.default.fileExists(atPath: $0.file.path) }
        }
        if let url = Bundle.main.url(forResource: "ios-builds", withExtension: "json"), let data = try? Data(contentsOf: url) {
            setCatalogue(data)
        }
        // A launch argument opens a page, for the screenshots taken in the simulator.
        let args = ProcessInfo.processInfo.arguments
        if let i = args.firstIndex(of: "-page"), i + 1 < args.count, let p = Page(rawValue: args[i + 1]) { page = p }
        if let i = args.firstIndex(of: "-settings"), i + 1 < args.count { UserDefaults.standard.set(Int(args[i + 1]) ?? 0, forKey: "settingsTab") }
        // No first-run setup on iOS (the owner, 2026-11-01: platforms where you cannot choose where builds go "should not have a
        // setup ... it auto chooses best"): the app keeps builds in its own storage, so it opens straight on its pages. The
        // `-setup` launch argument still shows the old steps for screenshots.
        if let i = args.firstIndex(of: "-setup"), i + 1 < args.count {
            setupStep = Int(args[i + 1])
        }
        startHeartbeat()
        Task { await afterSignIn() }
        Task { await loadCompat() }
    }

    /// Browse's Compatible / Not compatible: what the published list says for iOS. Adding a version there is all it
    /// takes for every installed app to show it as compatible.
    func loadCompat() async {
        guard let (data, response) = try? await URLSession.shared.data(from: URL(string: "https://retrora.org/downloads/compat.json")!),
              (response as? HTTPURLResponse)?.statusCode == 200,
              let doc = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any],
              let entries = doc["fortnite"] as? [[String: Any]] else { return }
        compatVersions = entries.compactMap { e in
            let platforms = (e["platforms"] as? [String]) ?? []
            return platforms.isEmpty || platforms.contains { $0.lowercased() == "ios" } ? e["version"] as? String : nil
        }
    }

    func compatible(_ build: RemoteBuild) -> Bool {
        build.name == season1Name || build.name == winterfestName || compatVersions.contains(build.version)
    }

    var username: String { session?.username ?? "Player" }

    // MARK: - Account

    func signedIn(_ s: API.Session) {
        session = s
        UserDefaults.standard.set(try? JSONEncoder().encode(s), forKey: "session")
        status = "Signed in to the backend as \(s.username)"
        startHeartbeat()
        Task { await afterSignIn() }
    }

    func signOut() {
        session = nil
        gameplayLoaded = false
        UserDefaults.standard.removeObject(forKey: "session")
        Keychain.setPassword(nil)
        heartbeat?.cancel()
        status = "Signed out"
    }

    private func afterSignIn() async {
        guard session != nil else { return }
        if gameplayPending { saveGameplay(gameplay) } else { await loadGameplay() }
    }

    /// setup.rs finish_setup: never shown again, and the page it asked for.
    func finishSetup() {
        UserDefaults.standard.set(true, forKey: "setupDone")
        setupStep = nil
        page = setupThenBrowse ? .browse : .library
        setupThenBrowse = false
        status = "Setup finished."
    }

    /// Runs `body` with the access token, refreshing it once if the server turned it down.
    func authed<T>(_ body: (String) async throws -> T) async throws -> T {
        guard let s = session else { throw API.Problem(message: "Sign in first (Account page).") }
        do { return try await body(s.access) } catch {
            guard let fresh = try? await API.refresh(s.refresh) else { throw error }
            session = fresh
            UserDefaults.standard.set(try? JSONEncoder().encode(fresh), forKey: "session")
            return try await body(fresh.access)
        }
    }

    private func startHeartbeat() {
        heartbeat?.cancel()
        guard session != nil else { return }
        heartbeat = Task { [weak self] in
            while !Task.isCancelled {
                if let self, let token = self.session?.access {
                    await API.heartbeat(token, self.running > 0 ? "In Fortnite on iOS" : "In the Retrora launcher on iOS")
                }
                try? await Task.sleep(nanoseconds: 25_000_000_000)
            }
        }
    }

    // MARK: - Settings > Fortnite (stored with the account)

    func loadGameplay() async {
        do {
            gameplay = try await authed { try await API.gameplay($0) }
            gameplayLoaded = true
        } catch { status = error.localizedDescription }
    }

    func saveGameplay(_ g: API.Gameplay) {
        let before = gameplay
        gameplay = g
        guard session != nil else {
            gameplayPending = true
            status = "Settings saved."
            return
        }
        Task {
            do {
                gameplay = try await authed { try await API.saveGameplay($0, g) }
                gameplayPending = false
                status = "Settings saved."
            } catch {
                gameplay = before
                status = error.localizedDescription
            }
        }
    }

    func syncBots(load: Bool) {
        Task {
            do {
                if load {
                    gameplay = try await authed { try await API.gameplay($0) }
                    status = "Bot settings loaded from your account."
                } else {
                    let g = gameplay
                    gameplay = try await authed { try await API.saveBots($0, on: g.bots, count: g.bot_count, difficulty: g.bot_difficulty) }
                    status = "Bot settings synced with your account."
                }
            } catch { status = "Could not sync bot settings: \(error.localizedDescription)" }
        }
    }

    // MARK: - Catalogue

    private func setCatalogue(_ data: Data) {
        guard var list = try? JSONDecoder().decode([RemoteBuild].self, from: data) else { return }
        // Season 1 (1.8.1) is always listed: Epic made no iPhone 1.8.1, so it is the Rust remake (Season1Remake.swift).
        if !list.contains(where: { $0.name == season1Name }) {
            list.append(RemoteBuild(name: season1Name, season: "Chapter 1 · Season 1", date: "2nd November 2017", engine: "1.8.1",
                                    mirrors: [season1URL.absoluteString], source: "Retrora (Rust remake)", game: Game.fortnite.rawValue))
        }
        // Winterfest 2023 (28.01): always listed under its season; download is refused until a remake/engine path exists.
        if !list.contains(where: { $0.name == winterfestName }) {
            list.append(RemoteBuild(name: winterfestName, season: "Winterfest 2023", date: "14th December 2023", engine: "28.01",
                                    mirrors: [winterfestPlayURL.absoluteString], source: "Retrora webport", game: Game.fortnite.rawValue))
        }
        catalogue = list.sorted { $0.versionKey.lexicographicallyPrecedes($1.versionKey) }
    }

    /// Browse > Reload: the list Retrora publishes, falling back to the one in the app.
    func reloadCatalogue() {
        loadingCatalogue = true
        status = "Fetching builds..."
        Task {
            defer { loadingCatalogue = false }
            if let (data, response) = try? await URLSession.shared.data(from: Store.catalogueURL),
               (response as? HTTPURLResponse)?.statusCode == 200 {
                setCatalogue(data)
            }
            status = "\(catalogue.count) builds in the catalogue"
        }
    }

    func groups(_ game: Game) -> [(String, Int)] {
        var counts: [String: Int] = [:]
        var order: [String] = []
        for b in catalogue where (b.game ?? "Fortnite") == game.rawValue && !b.isContent {
            if counts[b.grouping] == nil { order.append(b.grouping) }
            counts[b.grouping, default: 0] += 1
        }
        return order.map { ($0, counts[$0]!) }
    }

    // MARK: - Library

    func saveLibrary() {
        try? JSONEncoder().encode(builds).write(to: Store.folder.appendingPathComponent("library.json"))
    }

    func remove(_ build: Build) {
        if build.endpoint == "remake" {
            try? FileManager.default.removeItem(at: paksDirectory())
        } else {
            try? FileManager.default.removeItem(at: build.file)
        }
        builds.removeAll { $0.id == build.id }
        saveLibrary()
        status = "Removed \(build.label)"
    }

    /// "Check this build": the patched file is there, and the game is installed so Play can start it.
    func check(_ build: Build) {
        if build.endpoint == "winterfest-web" {
            status = "\(build.label): Play opens the Chapter 5 webport."
            return
        }
        if build.endpoint == "remake" {
            status = season1Installed()
                ? (season1EngineLinked() ? "\(build.label) is ready. Press Play." : "\(build.label) files are ready, but this Retrora build is missing the game engine. Update Retrora.")
                : "\(build.label): game files are missing. Remove it and download again."
            return
        }
        let present = FileManager.default.fileExists(atPath: build.file.path)
        let installed = build.urlScheme.flatMap { URL(string: "\($0)://") }.map { UIApplication.shared.canOpenURL($0) } ?? false
        status = !present ? "\(build.label): the patched IPA is missing. Remove it and download again."
            : installed ? "\(build.label) is patched for \(build.endpoint) and installed. Press Play."
            : "\(build.label) is patched for \(build.endpoint) but not installed yet. Press Play to install it."
    }

    /// Play: starts the installed game, or hands the patched IPA to a sideloading app to install it first.
    func play(_ build: Build) {
        if build.endpoint == "remake" {
            guard season1Installed() else { status = "Season 1's game files are missing. Remove it and download again."; return }
            if season1EngineLinked() {
                status = "Playing \(build.label)"
                running = 1
                playingSeason1 = true
                startHeartbeat()
            }
            else { status = "Season 1's game files are ready, but this Retrora build does not include the game yet. Update Retrora." }
            return
        }
        if build.endpoint == "winterfest-web" {
            status = "Opening the Chapter 5 webport…"
            UIApplication.shared.open(winterfestPlayURL) { [weak self] opened in
                guard let self else { return }
                self.status = opened ? "Opened the Chapter 5 webport." : "Could not open the Chapter 5 webport."
            }
            return
        }
        if let scheme = build.urlScheme, let url = URL(string: "\(scheme)://"), UIApplication.shared.canOpenURL(url) {
            status = "Launched \(build.label)"
            running = 1
            UIApplication.shared.open(url) { _ in
                // Settings > Launcher > After you press Play: Close ends Retrora once the game is up.
                if self.afterPlay == "close" { DispatchQueue.main.asyncAfter(deadline: .now() + 1) { exit(0) } }
            }
            startHeartbeat()
            return
        }
        status = "\(build.label) is not installed yet. Install the patched IPA with SideStore, AltStore or Sideloadly, then press Play again."
        share = build.file
    }

    // MARK: - Downloads (Browse)

    /// iOS always points builds at Retrora's servers (the owner, 2026-10-17).
    func endpoint() -> IPAPatcher.Endpoint {
        .hosted
    }

    func download(_ remote: RemoteBuild) {
        if jobs[remote.id].map({ [.downloading, .patching].contains($0.state) }) == true {
            status = "\(remote.name) is already downloading"
            return
        }
        guard !remote.mirrors.isEmpty else { status = "No download link for \(remote.name)."; return }
        if remote.name == season1Name { return downloadSeason1(remote) }
        if remote.name == winterfestName { return addWinterfestLobby(remote) }
        jobs[remote.id] = Job(id: remote.id, state: .downloading)
        status = content(for: remote) == nil ? "Downloading \(remote.name)"
            : "Downloading \(remote.name), then its game content (about 8 GB; keep about 20 GB free)"
        start(remote, mirror: 0)
    }

    private let season1 = PakDownloader()

    /// Winterfest 2023: no Epic IPA. Adds a My builds entry whose Play opens Retrora's hosted lobby (December mobile path).
    private func addWinterfestLobby(_ remote: RemoteBuild) {
        jobs[remote.id] = Job(id: remote.id, state: .done)
        let build = Build(label: "Winterfest 2023 · 28.01", version: "28.01", game: .fortnite, ipa: "Winterfest/.lobby",
                          bundleId: "org.retrora.launcher", urlScheme: nil, endpoint: "winterfest-web")
        if !builds.contains(build) { builds.append(build); saveLibrary() }
        status = "Chapter 5 Season 1 was added. Play opens the webport."
    }

    /// Season 1 (Rust): only the 1.8.1 game files, into the app's own storage; nothing to sideload. Shows in My builds when done.
    private func downloadSeason1(_ remote: RemoteBuild) {
        jobs[remote.id] = Job(id: remote.id, state: .downloading)
        status = "Downloading Season 1's game files (about 8.3 GB; keep about 10 GB free and the app open)"
        UIApplication.shared.isIdleTimerDisabled = true
        season1.onProgress = { [weak self] done, total in
            self?.jobs[remote.id]?.done = done
            self?.jobs[remote.id]?.total = total
        }
        season1.onFinish = { [weak self] error in
            guard let self else { return }
            UIApplication.shared.isIdleTimerDisabled = false
            if let error {
                if [.paused, .cancelled].contains(self.jobs[remote.id]?.state) { return }   // stopped on purpose
                self.jobs[remote.id]?.state = .failed(error); self.status = "Season 1: \(error)"; return
            }
            self.jobs[remote.id]?.state = .done
            let build = Build(label: "Season 1 (Rust)", version: "1.8.1", game: .fortnite, ipa: "Paks/.complete",
                              bundleId: "org.retrora.launcher", urlScheme: nil, endpoint: "remake")
            if !self.builds.contains(build) { self.builds.append(build); self.saveLibrary() }
            self.status = "Season 1 is ready. Play it from My builds."
        }
        season1.start()
    }

    /// The game content a build needs added (Chapter 2: the small IPA downloaded it from Epic on first start, and that is gone).
    func content(for remote: RemoteBuild) -> RemoteBuild? {
        catalogue.first { $0.isContent && $0.buildKey == remote.buildKey && !$0.mirrors.isEmpty }
    }

    private func start(_ remote: RemoteBuild, mirror: Int, content: RemoteBuild? = nil) {
        let item = content ?? remote
        guard mirror < item.mirrors.count, let url = URL(string: item.mirrors[mirror]) else { return failOrNext(remote, "a link is not valid", content: content) }
        let task = downloads.downloadTask(with: Store.direct(url))
        let key = content == nil ? remote.id : Store.contentPrefix + remote.id
        jobs[remote.id]?.mirror = mirror
        task.taskDescription = key
        tasks[key] = task
        started[remote.id] = (Date(), 0)
        task.resume()
    }

    /// The task key of a build's current download: its IPA, or (`content:<id>`) its game content.
    private func taskKey(_ id: String) -> String { jobs[id]?.content == true ? Store.contentPrefix + id : id }

    func pause(_ id: String) {
        if id == season1Name { jobs[id]?.state = .paused; season1.stop(); return }
        tasks[taskKey(id)]?.cancel(byProducingResumeData: { data in
            Task { @MainActor in
                self.jobs[id]?.resume = data
                self.jobs[id]?.state = .paused
            }
        })
    }

    func resume(_ id: String) {
        guard let job = jobs[id], let data = job.resume else {
            if let remote = catalogue.first(where: { $0.id == id }) { download(remote) }
            return
        }
        jobs[id]?.state = .downloading
        let task = downloads.downloadTask(withResumeData: data)
        task.taskDescription = taskKey(id)
        tasks[taskKey(id)] = task
        task.resume()
    }

    func cancel(_ id: String) {
        if id == season1Name { jobs[id]?.state = .cancelled; season1.stop(); status = "Download cancelled"; return }
        tasks[taskKey(id)]?.cancel()
        tasks[taskKey(id)] = nil
        if let ipa = pendingIPA.removeValue(forKey: id) { try? FileManager.default.removeItem(at: ipa) }
        jobs[id]?.state = .cancelled
        status = "Download cancelled"
    }

    /// A Google Drive page link becomes its direct download, as `net::resolve` does on Windows.
    static func direct(_ url: URL) -> URL {
        let s = url.absoluteString
        if s.contains("drive.google.com/file/d/"), let id = s.components(separatedBy: "/file/d/").last?.components(separatedBy: "/").first {
            return URL(string: "https://drive.usercontent.google.com/download?id=\(id)&export=download&confirm=t") ?? url
        }
        return url
    }

    nonisolated func urlSession(_ session: URLSession, downloadTask: URLSessionDownloadTask, didWriteData bytesWritten: Int64, totalBytesWritten: Int64, totalBytesExpectedToWrite: Int64) {
        // A content download reports against its build's job.
        guard let key = downloadTask.taskDescription else { return }
        let id = key.hasPrefix(Store.contentPrefix) ? String(key.dropFirst(Store.contentPrefix.count)) : key
        Task { @MainActor in
            guard var job = self.jobs[id] else { return }
            job.done = totalBytesWritten
            job.total = max(totalBytesExpectedToWrite, 0)
            if let (t0, b0) = self.started[id] {
                let dt = Date().timeIntervalSince(t0)
                if dt > 1 { job.speed = Double(totalBytesWritten - b0) / dt }
            }
            self.jobs[id] = job
        }
    }

    nonisolated func urlSession(_ session: URLSession, downloadTask: URLSessionDownloadTask, didFinishDownloadingTo location: URL) {
        guard let id = downloadTask.taskDescription else { return }
        // Kept before this returns (the file is removed afterwards), and only if it is an archive: a web page is not a build.
        let head = (try? FileHandle(forReadingFrom: location).readData(ofLength: 4)) ?? Data()
        var kept: URL?
        if head.starts(with: [0x50, 0x4B]) {
            let target = Store.folder.appendingPathComponent(".download-\(abs(id.hashValue)).\(id.hasPrefix(Store.contentPrefix) ? "zip" : "ipa")")
            try? FileManager.default.removeItem(at: target)
            if (try? FileManager.default.moveItem(at: location, to: target)) != nil { kept = target }
        }
        let file = kept
        Task { @MainActor in self.downloaded(id, file) }
    }

    nonisolated func urlSession(_ session: URLSession, task: URLSessionTask, didCompleteWithError error: Error?) {
        guard let error, let key = task.taskDescription else { return }
        let cancelled = (error as NSError).code == NSURLErrorCancelled
        Task { @MainActor in
            if cancelled { return }
            let isContent = key.hasPrefix(Store.contentPrefix)
            let id = isContent ? String(key.dropFirst(Store.contentPrefix.count)) : key
            // A dropped download carries what it needs to carry on from where it stopped (fortforge drops the 8 GB content part
            // way through): resumed, up to eight times, before it is started again or another mirror is tried.
            if let data = (error as NSError).userInfo[NSURLSessionDownloadTaskResumeData] as? Data, (self.resumes[key] ?? 0) < 8 {
                self.resumes[key, default: 0] += 1
                self.status = "Resuming the download (\(error.localizedDescription))"
                let task = self.downloads.downloadTask(withResumeData: data)
                task.taskDescription = key
                self.tasks[key] = task
                task.resume()
                return
            }
            if let remote = self.catalogue.first(where: { $0.id == id }) {
                self.failOrNext(remote, error.localizedDescription, content: isContent ? self.content(for: remote) : nil)
            }
        }
    }

    /// A download that failed or arrived damaged: the same mirror once more (some hosts drop long downloads part way), then the
    /// next mirror, then the build fails. `content` is the build's game content when that is what failed.
    private func failOrNext(_ remote: RemoteBuild, _ why: String, content: RemoteBuild? = nil) {
        let item = content ?? remote
        let mirror = jobs[remote.id]?.mirror ?? 0
        let attempt = "\(item.id)#\(mirror)"
        if !retried.contains(attempt) {
            retried.insert(attempt)
            status = "Retrying \(item.name) (\(why))"
            return start(remote, mirror: mirror, content: content)
        }
        if mirror + 1 < item.mirrors.count {
            status = "Trying another mirror for \(item.name) (\(why))"
            start(remote, mirror: mirror + 1, content: content)
        } else {
            if let ipa = pendingIPA.removeValue(forKey: remote.id) { try? FileManager.default.removeItem(at: ipa) }
            jobs[remote.id]?.state = .failed("Every mirror for \(item.name) failed: \(why)")
            status = "\(item.name) failed to download. Retry later, or try another build."
        }
    }

    private func downloaded(_ key: String, _ file: URL?) {
        let isContent = key.hasPrefix(Store.contentPrefix)
        let id = isContent ? String(key.dropFirst(Store.contentPrefix.count)) : key
        guard let remote = catalogue.first(where: { $0.id == id }) else { return }
        let contentRow = content(for: remote)
        guard let file else { return failOrNext(remote, "the link gave a web page, not the build", content: isContent ? contentRow : nil) }
        // A download that was cut off (no zip directory at its end) is not a build: the next mirror, not a failed patch.
        let whole = (try? FileHandle(forReadingFrom: file)).map { handle -> Bool in
            defer { try? handle.close() }
            return (try? IPAPatcher.entries(handle)) != nil
        } ?? false
        guard whole else {
            try? FileManager.default.removeItem(at: file)
            return failOrNext(remote, "the download was damaged", content: isContent ? contentRow : nil)
        }
        if !isContent, let contentRow {
            // The IPA is here; its game content next, and the two go into the app together.
            pendingIPA[id] = file
            jobs[id]?.content = true
            jobs[id]?.mirror = 0
            jobs[id]?.done = 0
            status = "Downloading the game content for \(remote.name) (about 8 GB)"
            return start(remote, mirror: 0, content: contentRow)
        }
        let ipa = isContent ? pendingIPA.removeValue(forKey: id) : file
        guard let ipa else { return failOrNext(remote, "its IPA is missing; download it again") }
        let contentFile = isContent ? file : nil
        jobs[id]?.state = .patching
        status = contentFile == nil ? "Patching \(remote.name) for Retrora's servers..."
            : "Building \(remote.name) with its game content (a few minutes)..."
        let endpoint = endpoint()
        // The game signs in by itself with the account's address and password, as the PC launcher passes them.
        let login = session.flatMap { s in Keychain.password().map { ("\(s.username)@retrora.local", $0) } }
        let label = "\(remote.version) (\(remote.name.replacingOccurrences(of: "Fortnite+Release-", with: "Release-")))"
        Task.detached(priority: .userInitiated) {
            let out = Store.folder.appendingPathComponent("\(remote.name).ipa")
            let result = Result { try IPAPatcher.patch(ipa, content: contentFile, to: out, endpoint: endpoint, login: login) }
            try? FileManager.default.removeItem(at: ipa)
            if let contentFile { try? FileManager.default.removeItem(at: contentFile) }
            if case .failure = result { try? FileManager.default.removeItem(at: out) }
            await MainActor.run {
                switch result {
                case .success(let patched):
                    let build = Build(label: label, version: remote.version, game: .fortnite, ipa: out.lastPathComponent,
                                      bundleId: patched.bundleId, urlScheme: patched.urlScheme, endpoint: endpoint.description)
                    self.builds.removeAll { $0.ipa == build.ipa }
                    self.builds.append(build)
                    self.saveLibrary()
                    self.jobs[id]?.state = .done
                    self.status = "\(remote.name) installed (\(patched.rewritten) server addresses pointed at Retrora). Press Play on My builds."
                case .failure(let error):
                    self.jobs[id]?.state = .failed(error.localizedDescription)
                    self.status = "\(remote.name) could not be patched: \(error.localizedDescription)"
                }
            }
        }
    }
}

extension Job.State {
    var word: String {
        switch self {
        case .downloading: return "Downloading"
        case .paused: return "Paused"
        case .patching: return "Patching"
        case .done: return "Installed"
        case .failed: return "Failed"
        case .cancelled: return "Cancelled"
        }
    }
}


/// The account password, for the game's own sign-in (the PC launcher keeps it in its encrypted secrets file).
enum Keychain {
    private static let query: [String: Any] = [kSecClass as String: kSecClassGenericPassword, kSecAttrService as String: "org.retrora.launcher", kSecAttrAccount as String: "password"]

    static func setPassword(_ password: String?) {
        SecItemDelete(query as CFDictionary)
        guard let password else { return }
        var add = query
        add[kSecValueData as String] = Data(password.utf8)
        add[kSecAttrAccessible as String] = kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
        SecItemAdd(add as CFDictionary, nil)
    }

    static func password() -> String? {
        var q = query
        q[kSecReturnData as String] = true
        q[kSecMatchLimit as String] = kSecMatchLimitOne
        var out: AnyObject?
        guard SecItemCopyMatching(q as CFDictionary, &out) == errSecSuccess, let data = out as? Data else { return nil }
        return String(data: data, encoding: .utf8)
    }
}
