// Season 1 (1.8.1) in the Retrora app: Epic made no 1.8.1 for iPhone, so it runs on Retrora's own engine (Season1View). Browse lists it as
// "1.8.1 (Rust)", Download runs this, Play calls the remake (startSeason1). Downloads Season 1 onto the phone: only the .pak files out of the 9 GB build zip, inflated straight into
// Documents/Paks while they arrive, so the zip itself is never stored. Uses ranged GETs: the zip's end records, then its
// central directory, then each .pak entry's bytes. A file that was not finished is downloaded again on the next start.
import Foundation
import Compression

let season1Name = "Fortnite+Release-1.8.1-CL-3729133 (Rust)"
let heightsURL = URL(string: "https://retrora.org/gamefiles/1.8.1/heights-1.8.1.bin")!
let season1URL = URL(string: "https://fortforge.co.uk/download/b5b3b7a9-4875-445b-8e16-f2f3729dc5dd/build")!
/// Winterfest 2023 (Ch5S1 / 28.01): listed in Browse so the season is covered; Epic never shipped an iPhone 28.01.
let winterfestName = "Fortnite+Release-28.01-CL-30313795 (Rust)"
let winterfestPlayURL = URL(string: "https://retrora.org/play/28.01/")!

struct ZipEntry {
    let name: String
    let method: UInt16
    let compressedSize: UInt64
    let size: UInt64
    let localHeaderOffset: UInt64
}

enum DownloadError: LocalizedError {
    case http(Int), notZip, badDirectory, unsupported(UInt16), inflate
    var errorDescription: String? {
        switch self {
        case .http(let c): return "The server answered \(c)."
        case .notZip: return "The download is not a zip. Try again later."
        case .badDirectory: return "The zip's file list could not be read."
        case .unsupported(let m): return "A file in the zip uses compression \(m)."
        case .inflate: return "A game file could not be unpacked."
        }
    }
}

func paksDirectory() -> URL {
    FileManager.default.urls(for: .documentDirectory, in: .userDomainMask)[0].appendingPathComponent("Paks", isDirectory: true)
}

/// Marker written after every pak finished, so a half-written file is never taken as complete.
private func doneMarker() -> URL { paksDirectory().appendingPathComponent(".complete") }

func season1Installed() -> Bool {
    FileManager.default.fileExists(atPath: doneMarker().path) && FileManager.default.fileExists(atPath: paksDirectory().appendingPathComponent("heights-1.8.1.bin").path)
}

@MainActor
final class PakDownloader: ObservableObject {
    @Published var status = "Getting ready"
    @Published var progress: Double = 0
    @Published var failed: String?
    @Published var done = season1Installed()

    private var total: UInt64 = 1
    private var received: UInt64 = 0
    private var resolvedURL: URL?

    private var work: Task<Void, Never>?
    /// Pause / Cancel: finished files stay; Download again picks up from the next one.
    func stop() { work?.cancel(); work = nil }

    func start() {
        failed = nil
        work?.cancel()
        work = Task {
            do {
                try await run()
                done = true
                onFinish?(nil)
            } catch is CancellationError {
                return
            } catch {
                failed = error.localizedDescription
                onFinish?(error.localizedDescription)
            }
        }
    }

    private func run() async throws {
        let fm = FileManager.default
        try fm.createDirectory(at: paksDirectory(), withIntermediateDirectories: true)
        status = "Reading the file list"
        let entries = try await centralDirectory().filter { $0.name.contains("/Content/Paks/") && $0.name.hasSuffix(".pak") }
        guard !entries.isEmpty else { throw DownloadError.badDirectory }
        total = entries.reduce(0) { $0 + $1.compressedSize }
        received = 0
        for (i, entry) in entries.enumerated() {
            let file = paksDirectory().appendingPathComponent((entry.name as NSString).lastPathComponent)
            let size = (try? fm.attributesOfItem(atPath: file.path)[.size] as? UInt64) ?? nil
            if size == entry.size { received += entry.compressedSize; publish(); continue }
            status = "Downloading game files \(i + 1) of \(entries.count)"
            try await fetch(entry, to: file)
        }
        // The island's heights, baked by Retrora from the build's landscape (the same file the Xbox app downloads).
        let heights = paksDirectory().appendingPathComponent("heights-1.8.1.bin")
        if !fm.fileExists(atPath: heights.path) {
            status = "Downloading the island"
            let (data, resp) = try await URLSession.shared.data(from: heightsURL)
            let code = (resp as? HTTPURLResponse)?.statusCode ?? 0
            guard code == 200 else { throw DownloadError.http(code) }
            guard data.prefix(4) == Data("RHM1".utf8) else { throw DownloadError.badDirectory }   // magic, not status (AGENTS.md)
            try data.write(to: heights, options: .atomic)
        }
        fm.createFile(atPath: doneMarker().path, contents: Data())
    }

    /// Store mirrors this into the Browse row's progress bar.
    var onProgress: ((Int64, Int64) -> Void)?
    /// nil on success, else why it stopped.
    var onFinish: ((String?) -> Void)?
    private func publish() { progress = Double(received) / Double(total); onProgress?(Int64(received), Int64(total)) }

    // MARK: ranged reads

    private func resolveDownloadURL(forceRefresh: Bool = false) async throws -> URL {
        if !forceRefresh, let cached = resolvedURL { return cached }
        final class NoRedirect: NSObject, URLSessionTaskDelegate {
            func urlSession(_ session: URLSession, task: URLSessionTask,
                            willPerformHTTPRedirection response: HTTPURLResponse,
                            newRequest request: URLRequest,
                            completionHandler: @escaping (URLRequest?) -> Void) {
                completionHandler(nil)
            }
        }
        let session = URLSession(configuration: .ephemeral, delegate: NoRedirect(), delegateQueue: nil)
        defer { session.invalidateAndCancel() }
        var req = URLRequest(url: season1URL)
        req.setValue("Mozilla/5.0", forHTTPHeaderField: "User-Agent")
        req.setValue("bytes=0-3", forHTTPHeaderField: "Range")
        let (_, resp) = try await session.data(for: req)
        if let http = resp as? HTTPURLResponse,
           (300..<400).contains(http.statusCode),
           let loc = http.value(forHTTPHeaderField: "Location"),
           let target = URL(string: loc, relativeTo: season1URL)?.absoluteURL {
            resolvedURL = target
            return target
        }
        resolvedURL = season1URL
        return season1URL
    }

    private func range(_ start: UInt64, _ end: UInt64) async throws -> Data {
        for attempt in 0..<2 {
            let url = try await resolveDownloadURL(forceRefresh: attempt > 0)
            var req = URLRequest(url: url)
            req.setValue("Mozilla/5.0", forHTTPHeaderField: "User-Agent")
            req.setValue("bytes=\(start)-\(end)", forHTTPHeaderField: "Range")
            let (data, resp) = try await URLSession.shared.data(for: req)
            let code = (resp as? HTTPURLResponse)?.statusCode ?? 0
            if code == 206 { return data }
            if attempt == 0 && (code == 401 || code == 403 || code == 410 || code == 200) {
                resolvedURL = nil
                continue
            }
            throw DownloadError.http(code)
        }
        throw DownloadError.http(0)
    }

    private func totalLength() async throws -> UInt64 {
        for attempt in 0..<2 {
            let url = try await resolveDownloadURL(forceRefresh: attempt > 0)
            var req = URLRequest(url: url)
            req.setValue("Mozilla/5.0", forHTTPHeaderField: "User-Agent")
            req.setValue("bytes=0-3", forHTTPHeaderField: "Range")
            let (data, resp) = try await URLSession.shared.data(for: req)
            let code = (resp as? HTTPURLResponse)?.statusCode ?? 0
            if code == 206, let http = resp as? HTTPURLResponse {
                // Magic bytes, not the HTTP status, decide that this is the build (AGENTS.md).
                guard data.prefix(2) == Data([0x50, 0x4B]) else { throw DownloadError.notZip }
                guard let cr = http.value(forHTTPHeaderField: "Content-Range"), let slash = cr.lastIndex(of: "/"),
                      let len = UInt64(cr[cr.index(after: slash)...]) else { throw DownloadError.badDirectory }
                return len
            }
            if attempt == 0 && (code == 401 || code == 403 || code == 410 || code == 200) {
                resolvedURL = nil
                continue
            }
            throw DownloadError.http(code)
        }
        throw DownloadError.http(0)
    }

    private func centralDirectory() async throws -> [ZipEntry] {
        let len = try await totalLength()
        let tailSize: UInt64 = min(len, 65_536 + 22 + 20 + 56)
        let tail = try await range(len - tailSize, len - 1)
        guard let eocd = tail.lastSignature(0x06054b50) else { throw DownloadError.badDirectory }
        var cdSize = UInt64(tail.u32(eocd + 12)), cdOffset = UInt64(tail.u32(eocd + 16))
        if cdOffset == 0xFFFF_FFFF || cdSize == 0xFFFF_FFFF, let loc = tail.lastSignature(0x07064b50) {
            let z64 = tail.u64(loc + 8)
            let z = try await range(z64, z64 + 55)
            guard z.u32(0) == 0x06064b50 else { throw DownloadError.badDirectory }
            cdSize = z.u64(40); cdOffset = z.u64(48)
        }
        let cd = try await range(cdOffset, cdOffset + cdSize - 1)
        var out: [ZipEntry] = []
        var p = 0
        while p + 46 <= cd.count, cd.u32(p) == 0x02014b50 {
            let method = cd.u16(p + 10)
            var comp = UInt64(cd.u32(p + 20)), size = UInt64(cd.u32(p + 24))
            let nameLen = Int(cd.u16(p + 28)), extraLen = Int(cd.u16(p + 30)), commentLen = Int(cd.u16(p + 32))
            guard p + 46 + nameLen + extraLen + commentLen <= cd.count else { throw DownloadError.badDirectory }
            var offset = UInt64(cd.u32(p + 42))
            let name = String(decoding: cd[(cd.startIndex + p + 46)..<(cd.startIndex + p + 46 + nameLen)], as: UTF8.self)
            // Zip64 extra field: only the values that were 0xFFFFFFFF are present, in this order.
            var e = p + 46 + nameLen
            let eEnd = e + extraLen
            while e + 4 <= eEnd {
                let id = cd.u16(e), sz = Int(cd.u16(e + 2))
                guard e + 4 + sz <= eEnd else { throw DownloadError.badDirectory }
                if id == 0x0001 {
                    var q = e + 4
                    let fEnd = q + sz
                    if size == 0xFFFF_FFFF { guard q + 8 <= fEnd else { throw DownloadError.badDirectory }; size = cd.u64(q); q += 8 }
                    if comp == 0xFFFF_FFFF { guard q + 8 <= fEnd else { throw DownloadError.badDirectory }; comp = cd.u64(q); q += 8 }
                    if offset == 0xFFFF_FFFF { guard q + 8 <= fEnd else { throw DownloadError.badDirectory }; offset = cd.u64(q) }
                }
                e += 4 + sz
            }
            out.append(ZipEntry(name: name, method: method, compressedSize: comp, size: size, localHeaderOffset: offset))
            p = eEnd + commentLen
        }
        return out
    }

    // MARK: one entry, inflated while it streams

    private func fetch(_ entry: ZipEntry, to file: URL) async throws {
        guard entry.method == 8 || entry.method == 0 else { throw DownloadError.unsupported(entry.method) }
        let header = try await range(entry.localHeaderOffset, entry.localHeaderOffset + 29)
        guard header.u32(0) == 0x04034b50 else { throw DownloadError.badDirectory }
        let dataStart = entry.localHeaderOffset + 30 + UInt64(header.u16(26)) + UInt64(header.u16(28))
        let partial = file.appendingPathExtension("part")
        var pos: UInt64 = 0
        if entry.method == 0,
           let existing = (try? FileManager.default.attributesOfItem(atPath: partial.path)[.size] as? UInt64),
           existing > 0, existing < entry.compressedSize {
            pos = existing
            received += existing
        } else {
            FileManager.default.createFile(atPath: partial.path, contents: nil)
        }
        let out = try FileHandle(forWritingTo: partial)
        if pos > 0 { try out.seek(toOffset: pos) }
        defer { try? out.close() }

        // 32 MB ranged pieces: plain requests (each retried), memory stays small, progress moves steadily.
        let inflater = entry.method == 8 ? try Inflater() : nil
        let piece: UInt64 = 32 << 20
        while pos < entry.compressedSize {
            try Task.checkCancellation()
            let end = min(pos + piece, entry.compressedSize) - 1
            let expected = Int(end - pos + 1)
            var fetched: Data?
            for attempt in 0..<8 {
                do {
                    let chunk = try await range(dataStart + pos, dataStart + end)
                    guard chunk.count == expected else { throw DownloadError.http(206) }
                    fetched = chunk
                    break
                } catch is CancellationError {
                    throw CancellationError()
                } catch {
                    if attempt == 7 { throw error }
                    try await Task.sleep(nanoseconds: 2_000_000_000)
                }
            }
            guard let chunk = fetched else { throw DownloadError.http(0) }
            let isLast = end + 1 == entry.compressedSize
            try out.write(contentsOf: inflater.map { try $0.feed(chunk, final: isLast) } ?? chunk)
            received += UInt64(chunk.count); publish()
            pos = end + 1
        }
        try out.close()
        let written = (try FileManager.default.attributesOfItem(atPath: partial.path)[.size] as? UInt64) ?? 0
        guard written == entry.size else { throw DownloadError.inflate }
        try? FileManager.default.removeItem(at: file)
        try FileManager.default.moveItem(at: partial, to: file)
    }
}

/// Raw deflate (zip method 8) through Apple's Compression framework, fed piece by piece.
final class Inflater {
    private var stream = compression_stream(dst_ptr: UnsafeMutablePointer<UInt8>(bitPattern: 1)!, dst_size: 0,
                                            src_ptr: UnsafePointer<UInt8>(bitPattern: 1)!, src_size: 0, state: nil)
    private let buffer = UnsafeMutablePointer<UInt8>.allocate(capacity: 1 << 20)

    init() throws {
        guard compression_stream_init(&stream, COMPRESSION_STREAM_DECODE, COMPRESSION_ZLIB) == COMPRESSION_STATUS_OK else {
            throw DownloadError.inflate
        }
    }
    deinit { compression_stream_destroy(&stream); buffer.deallocate() }

    func feed(_ input: Data, final: Bool = false) throws -> Data {
        var out = Data()
        try input.withUnsafeBytes { (raw: UnsafeRawBufferPointer) in
            stream.src_ptr = raw.bindMemory(to: UInt8.self).baseAddress ?? UnsafePointer<UInt8>(bitPattern: 1)!
            stream.src_size = raw.count
            while true {
                stream.dst_ptr = buffer; stream.dst_size = 1 << 20
                let st = compression_stream_process(&stream, final ? Int32(COMPRESSION_STREAM_FINALIZE.rawValue) : 0)
                out.append(buffer, count: (1 << 20) - stream.dst_size)
                if st == COMPRESSION_STATUS_ERROR { throw DownloadError.inflate }
                if st == COMPRESSION_STATUS_END { break }
                if stream.src_size == 0 && stream.dst_size > 0 { break }
            }
        }
        return out
    }
}

private extension Data {
    func u16(_ i: Int) -> UInt16 { self[startIndex + i ..< startIndex + i + 2].enumerated().reduce(0) { $0 | UInt16($1.element) << (8 * $1.offset) } }
    func u32(_ i: Int) -> UInt32 { self[startIndex + i ..< startIndex + i + 4].enumerated().reduce(0) { $0 | UInt32($1.element) << (8 * $1.offset) } }
    func u64(_ i: Int) -> UInt64 { self[startIndex + i ..< startIndex + i + 8].enumerated().reduce(0) { $0 | UInt64($1.element) << (8 * $1.offset) } }
    /// Offset of the last little-endian occurrence of a 4-byte signature.
    func lastSignature(_ sig: UInt32) -> Int? {
        guard count >= 4 else { return nil }
        for i in stride(from: count - 4, through: 0, by: -1) where u32(i) == sig { return i }
        return nil
    }
}
