import SwiftUI

@main
struct RetroraApp: App {
    @StateObject private var store = Store()
    @Environment(\.scenePhase) private var phase
    var body: some Scene {
        WindowGroup {
            Shell()
                .environmentObject(store)
                .preferredColorScheme(.dark)
                // Season 1 (1.8.1) runs inside Retrora, full screen (Season1View.swift).
                .fullScreenCover(isPresented: $store.playingSeason1) {
                    Season1View(
                        token: store.session?.access,
                        name: store.username,
                        refreshToken: { try? await store.authed { $0 } }
                    ) { store.playingSeason1 = false; store.running = 0 }
                }
                .onChange(of: phase) { now in
                    // Back from the game: nothing is running any more (unless Season 1 is open inside Retrora).
                    if now == .active && !store.playingSeason1 { store.running = 0 }
                }
        }
    }
}

/// The Windows launcher's frame: header (logo, wordmark, pills), the side navigation (LIBRARY, GAME, the
/// account at the bottom), the page, and the status bar. On a narrow iPhone screen the navigation sits across
/// the top instead of down the side; it is the same items.
struct Shell: View {
    @EnvironmentObject var store: Store

    var body: some View {
        if store.setupStep != nil {
            SetupView()
        } else {
            shell
        }
    }

    var shell: some View {
        GeometryReader { geo in
            let wide = geo.size.width >= 700
            VStack(spacing: 0) {
                Header()
                Rule()
                if wide {
                    HStack(spacing: 0) {
                        Sidebar().frame(width: 196)
                        Rectangle().fill(Theme.outline).frame(width: 1)
                        PageView()
                    }
                } else {
                    TopNav()
                    Rule()
                    PageView()
                }
                StatusBar()
            }
            .background(Theme.backdrop.ignoresSafeArea())
        }
        .sheet(item: Binding(get: { store.share.map(ShareItem.init) }, set: { if $0 == nil { store.share = nil } })) { item in
            ShareSheet(url: item.url)
        }
    }
}

struct ShareItem: Identifiable { let url: URL; var id: URL { url } }

struct ShareSheet: UIViewControllerRepresentable {
    let url: URL
    func makeUIViewController(context: Context) -> UIActivityViewController { UIActivityViewController(activityItems: [url], applicationActivities: nil) }
    func updateUIViewController(_ controller: UIActivityViewController, context: Context) {}
}

struct Header: View {
    @EnvironmentObject var store: Store
    var body: some View {
        HStack(spacing: 8) {
            Image("Logo").resizable().frame(width: 30, height: 30).clipShape(RoundedRectangle(cornerRadius: 7))
            VStack(alignment: .leading, spacing: 0) {
                Text("RETRORA").font(Theme.font(23, bold: true)).foregroundColor(Theme.purpleBright)
                Caption("BY NAVURYX")
            }
            Spacer()
            if store.running > 0 { Pill(text: "\(store.running) running", accent: Theme.ok) }
            if let name = store.session?.username {
                Pill(text: "signed in as \(name)", accent: Theme.blueBright)
            } else {
                Pill(text: "not signed in", accent: Theme.textDim)
            }
        }
        .padding(.horizontal, 14).frame(height: 56)
        .background(Theme.surface)
    }
}

struct Sidebar: View {
    @EnvironmentObject var store: Store
    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            Caption("LIBRARY").padding(.bottom, 4)
            ForEach(Page.allCases, id: \.self) { page in NavRow(text: page.rawValue, selected: store.page == page) { store.page = page } }
            Caption("GAME").padding(.top, 18).padding(.bottom, 4)
            ForEach(Game.allCases, id: \.self) { game in NavRow(text: game.rawValue, selected: store.tab == game) { store.tab = game } }
            Spacer()
            // Join the Discord, always one click away (as on Windows), then the version where the account name was.
            NavRow(text: "Join the Discord", selected: false) { UIApplication.shared.open(SetupView.discord) }
            Rule()
            Caption("RETRORA \(Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? "")")
            Text(store.builds.count == 1 ? "1 build installed" : "\(store.builds.count) builds installed").font(Theme.font(13)).foregroundColor(Theme.textDim)
        }
        .padding(14)
        .frame(maxHeight: .infinity, alignment: .top)
        .background(Theme.surface)
    }
}

/// The same navigation across the top, for a phone held upright.
struct TopNav: View {
    @EnvironmentObject var store: Store
    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            FlowLayout(spacing: 6) {
                ForEach(Page.allCases, id: \.self) { page in
                    Segment(page.rawValue, store.page == page) { store.page = page }
                }
            }
            FlowLayout(spacing: 6) {
                ForEach(Game.allCases, id: \.self) { game in
                    Segment(game.rawValue, store.tab == game) { store.tab = game }
                }
            }
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 8)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Theme.surface)
    }
}

struct NavRow: View {
    let text: String
    let selected: Bool
    let action: () -> Void
    var body: some View {
        Button(action: action) {
            Text(text)
                .font(Theme.font(15, bold: selected))
                .foregroundColor(selected ? .white : Theme.textDim)
                .frame(maxWidth: .infinity, minHeight: 32, alignment: .leading)
                .padding(.horizontal, 10)
                .background(RoundedRectangle(cornerRadius: 6).fill(selected ? Theme.surfaceHigh : .clear))
        }
        .buttonStyle(.plain)
    }
}

struct StatusBar: View {
    @EnvironmentObject var store: Store
    var body: some View {
        HStack {
            Text(store.status).font(Theme.font(13)).foregroundColor(Theme.textDim).lineLimit(2)
            Spacer()
            let active = store.jobs.values.filter { [.downloading, .patching].contains($0.state) }.count
            if store.running > 0 { Text("\(store.running) game(s) open").font(Theme.font(13)).foregroundColor(Theme.ok) }
            if active > 0 { Text("\(active) job(s) running").font(Theme.font(13)).foregroundColor(Theme.purpleBright) }
        }
        .padding(10)
        .background(Theme.surface)
    }
}

struct PageView: View {
    @EnvironmentObject var store: Store
    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 10) {
                switch store.page {
                case .library: LibraryPage()
                case .browse: BrowsePage()
                case .account: AccountPage()
                case .settings: SettingsPage()
                }
            }
            .padding(16)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
    }
}

// MARK: - My builds

/// Play on a friend's PC: a friend hosting from Retrora on Windows (its Play with friends page) gives a code. The iPhone game is a
/// different version from the PC's, so the match is played in Retrora's browser version of 1.8.1, joined to that PC's server
/// through Retrora's relay (`/play/?friend=CODE`).
struct FriendJoin: View {
    @State private var code = ""
    @State private var note = ""
    var body: some View {
        Caption("PLAY ON A FRIEND'S PC").padding(.top, 6)
        HStack(spacing: 8) {
            Field(hint: "Friend's code", text: $code).frame(maxWidth: 160)
            Button("Join") {
                let clean = code.uppercased().filter { $0.isLetter || $0.isNumber }
                guard clean.count == 6, let url = URL(string: "https://retrora.org/play/?friend=\(clean)") else {
                    note = "A friend's code is 6 letters and numbers, from their Play with friends page."
                    return
                }
                note = "Opening the match on your friend's PC."
                UIApplication.shared.open(url)
            }.buttonStyle(Secondary())
        }
        if !note.isEmpty { Text(note).font(Theme.font(12)).foregroundColor(Theme.textDim) }
    }
}

struct LibraryPage: View {
    @EnvironmentObject var store: Store
    var body: some View {
        PageHeader(title: "My builds", subtitle: "Everything installed on this device. Play, or remove a build you no longer want.")
        HStack(spacing: 26) {
            Stat(value: "\(store.builds.count)", caption: "BUILDS")
            Stat(value: "\(store.jobs.values.filter { [.downloading, .patching].contains($0.state) }.count)", caption: "DOWNLOADING")
            Stat(value: "\(store.running)", caption: "RUNNING")
            Stat(value: store.tab.rawValue, caption: "GAME")
        }
        Rule()
        FriendJoin()
        let shown = store.builds.filter { $0.game == store.tab }
        if shown.isEmpty {
            EmptyState(message: "No \(store.tab.rawValue) builds yet", action: "Download one from Browse.")
        }
        ForEach(shown) { build in
            Card {
                HStack {
                    VStack(alignment: .leading, spacing: 2) {
                        Text(build.label).font(Theme.font(16, bold: true)).foregroundColor(Theme.text)
                        Text("Version \(build.version)").font(Theme.font(13)).foregroundColor(Theme.textDim)
                    }
                    Spacer()
                    Menu {
                        Button("Check this build") { store.check(build) }
                        Divider()
                        Button("Remove from library", role: .destructive) { store.remove(build) }
                    } label: {
                        Text("More").font(Theme.font(14)).foregroundColor(Theme.text).padding(.horizontal, 12).frame(minHeight: 28)
                            .background(RoundedRectangle(cornerRadius: 6).fill(Theme.surfaceHigh))
                    }
                    Button("Play") { store.play(build) }.buttonStyle(Primary()).frame(minWidth: 110)
                }
            }
        }
    }
}

// MARK: - Browse

struct BrowsePage: View {
    @EnvironmentObject var store: Store
    @State private var search = ""
    @State private var group: String?
    var body: some View {
        PageHeader(title: "Browse", subtitle: "Archived client builds, ready to download and install.")
        HStack(spacing: 8) {
            ForEach(Game.allCases, id: \.self) { game in Segment(game.rawValue, store.tab == game) { store.tab = game; group = nil } }
            Button("Reload") { store.reloadCatalogue() }.buttonStyle(Secondary()).padding(.leading, 10)
        }
        let groups = store.groups(store.tab)
        let total = groups.reduce(0) { $0 + $1.1 }
        HStack(spacing: 8) {
            Caption("SEARCH")
            Field(hint: "Search builds", text: $search).frame(maxWidth: 260)
            if !search.isEmpty { Button("Clear") { search = "" }.buttonStyle(Small()) }
            if !groups.isEmpty {
                Caption(store.tab == .fortnite ? "SEASON" : "ERA").padding(.leading, 8)
                Menu {
                    Button("All  ·  \(total)") { group = nil }
                    ForEach(groups, id: \.0) { g in Button("\(g.0)  ·  \(g.1)") { group = g.0 } }
                } label: {
                    Text(group ?? "All  ·  \(total)").font(Theme.font(14)).foregroundColor(Theme.text).lineLimit(1)
                        .padding(.horizontal, 10).frame(minHeight: 28)
                        .background(RoundedRectangle(cornerRadius: 6).fill(Theme.surfaceHigh))
                        .overlay(RoundedRectangle(cornerRadius: 6).stroke(Theme.outline))
                }
            }
        }
        if groups.isEmpty {
            if store.loadingCatalogue {
                EmptyState(message: "Loading the \(store.tab.rawValue) list", action: "Reading the archives. This takes a few seconds.")
            } else {
                EmptyState(message: "No \(store.tab.rawValue) list came back", action: "The archives could not be read. Press Reload to try again.")
            }
        } else {
            // Builds Retrora plays first, as on Windows.
            let matches = store.catalogue.filter {
                // A build's game content is not a build: it is downloaded with its build and added into it.
                !$0.isContent && ($0.game ?? "Fortnite") == store.tab.rawValue && (group == nil || $0.grouping == group) && (search.isEmpty || $0.name.localizedCaseInsensitiveContains(search))
            }.sorted { store.compatible($0) && !store.compatible($1) }
            Text("\(matches.count) build\(matches.count == 1 ? "" : "s") \(matches.count == 1 ? "matches" : "match")").font(Theme.font(13)).foregroundColor(Theme.textDim)
            LazyVStack(spacing: 6) {
                ForEach(matches) { remote in BrowseRow(remote: remote) }
            }
        }
    }
}

struct BrowseRow: View {
    @EnvironmentObject var store: Store
    let remote: RemoteBuild
    @State private var details = false
    var body: some View {
        let job = store.jobs[remote.id]
        Card {
            HStack(alignment: .center) {
                VStack(alignment: .leading, spacing: 2) {
                    HStack(spacing: 6) {
                        Text(remote.grouping).font(Theme.font(15, bold: true)).foregroundColor(Theme.royalPurple)
                        Text(remote.name).font(Theme.font(11)).foregroundColor(Theme.textDim).lineLimit(1)
                        Pill(text: store.compatible(remote) ? "Compatible" : "Not compatible", accent: store.compatible(remote) ? Theme.ok : Theme.textFaint)
                    }
                    if let date = remote.date, !date.isEmpty { Text(date).font(Theme.font(11)).foregroundColor(Theme.textDim) }
                }
                Spacer()
                switch job?.state {
                case .paused?:
                    Text("Paused").font(Theme.font(11)).foregroundColor(Theme.textDim)
                    Button("Resume") { store.resume(remote.id) }.buttonStyle(Primary())
                    Button("Cancel") { store.cancel(remote.id) }.buttonStyle(Secondary())
                case .done?:
                    Text("Installed").font(Theme.font(14)).foregroundColor(Theme.textDim)
                case .failed?:
                    Button("Retry") { store.download(remote) }.buttonStyle(Primary())
                case .downloading?, .patching?:
                    Button("Pause") { store.pause(remote.id) }.buttonStyle(Secondary()).disabled(job?.state == .patching)
                    Button("Cancel") { store.cancel(remote.id) }.buttonStyle(Secondary()).disabled(job?.state == .patching)
                case .cancelled?, nil:
                    Button("Download") { store.download(remote) }.buttonStyle(Primary())
                }
            }
            if let job, [.downloading, .paused, .patching].contains(job.state) {
                if job.total > 0 {
                    ProgressView(value: Double(job.done), total: Double(job.total)).tint(Theme.royalBlue)
                    HStack {
                        Text("\(job.state.word)  \(bytes(job.done)) / \(bytes(job.total))").font(Theme.font(11)).foregroundColor(Theme.textDim)
                        if job.state == .downloading && job.speed > 0 { Text("\(bytes(Int64(job.speed)))/s").font(Theme.font(11)).foregroundColor(Theme.textDim) }
                    }
                } else {
                    Text(job.state == .downloading ? "Checking download mirrors..." : job.state.word).font(Theme.font(11)).foregroundColor(Theme.textDim)
                }
            }
            if case .failed(let reason)? = job?.state {
                Text(reason.contains("space") ? "Not enough storage. Free some space, then retry." : "Download failed. Retry to check the available mirrors.")
                    .font(Theme.font(11)).foregroundColor(Theme.danger)
                DisclosureGroup("Details", isExpanded: $details) { Text(reason).font(Theme.font(11)).foregroundColor(Theme.textDim) }
                    .font(Theme.font(12)).foregroundColor(Theme.textDim)
            }
        }
    }
}

func bytes(_ n: Int64) -> String { ByteCountFormatter.string(fromByteCount: n, countStyle: .binary) }

// MARK: - Account

struct AccountPage: View {
    @EnvironmentObject var store: Store
    @State private var user = ""
    @State private var pass = ""
    @State private var busy = false
    var body: some View {
        PageHeader(title: "Account", subtitle: "Your sign-in, and where Retrora looks for its services.")
        Heading("Sign in")
        Para("This is the account the online services check. The name here is also the name the game shows on its mode-select screen.")
        Caption("USERNAME").padding(.top, 6)
        Field(hint: "Your Retrora username", text: $user)
        Caption("PASSWORD").padding(.top, 6)
        Field(hint: "At least 8 characters", text: $pass, secure: true)
        HStack(spacing: 8) {
            let ready = !busy && !user.trimmingCharacters(in: .whitespaces).isEmpty && !pass.isEmpty
            Button("Sign in") { go(create: false) }.buttonStyle(Primary()).disabled(!ready)
            Button("Create account") { go(create: true) }.buttonStyle(Secondary()).disabled(!ready)
        }
        .padding(.top, 10)
        if let name = store.session?.username {
            HStack(spacing: 8) {
                Text("Signed in").font(Theme.font(14)).foregroundColor(Theme.ok)
                Text(name).font(Theme.font(14, bold: true)).foregroundColor(Theme.accent)
                Button("Sign out") { store.signOut() }.buttonStyle(Small())
            }
            .padding(.top, 8)
        } else {
            Text("Not signed in. Builds launch as \u{201c}Player\u{201d} until you do.").font(Theme.font(14)).foregroundColor(Theme.textDim).padding(.top, 8)
        }
    }
    func go(create: Bool) {
        busy = true
        Task {
            do {
                let u = user.trimmingCharacters(in: .whitespaces)
                store.signedIn(create ? try await API.create(u, pass) : try await API.signIn(u, pass))
                Keychain.setPassword(pass)
                pass = ""
            } catch { store.status = error.localizedDescription }
            busy = false
        }
    }
}
