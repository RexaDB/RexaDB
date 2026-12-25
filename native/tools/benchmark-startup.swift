// swift tools/benchmark-startup.swift /path/to/rexadb [/path/to/other/rexadb]
// Measures process start to first visible normal window, not settled content.
// One unmeasured launch per binary and eleven alternating rounds on a shared,
// disposable profile. Run with the screen unlocked and no other launches.
import CoreGraphics
import Foundation

func visible(_ pid: Int32) -> Bool {
    let list = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements],
                                         kCGNullWindowID) as? [[String: Any]] ?? []
    return list.contains { window in
        guard window[kCGWindowOwnerPID as String] as? Int32 == pid,
              window[kCGWindowLayer as String] as? Int == 0,
              let bounds = window[kCGWindowBounds as String] as? [String: Double]
        else { return false }
        return (bounds["Width"] ?? 0) > 400 && (bounds["Height"] ?? 0) > 300
    }
}

func launch(_ binary: String, _ home: URL, warmup: Bool) throws -> Double {
    let app = Process()
    app.executableURL = URL(fileURLWithPath: binary)
    var env = ProcessInfo.processInfo.environment
    env["HOME"] = home.path
    env["REXADB_DATA_DIR"] = home.appendingPathComponent("profile").path
    env.removeValue(forKey: "REXA_ROUTE")
    env.removeValue(forKey: "REXA_OPEN_VIEW")
    app.environment = env
    app.standardOutput = FileHandle.nullDevice
    let start = DispatchTime.now().uptimeNanoseconds
    try app.run()
    defer {
        if app.isRunning { app.terminate() }
        app.waitUntilExit()
        usleep(200_000)
    }
    while !visible(app.processIdentifier) {
        guard app.isRunning, DispatchTime.now().uptimeNanoseconds - start < 10_000_000_000 else {
            throw NSError(domain: "Startup", code: 1, userInfo: [
                NSLocalizedDescriptionKey: "No visible window for \(binary)"])
        }
        usleep(1500)
    }
    let elapsed = Double(DispatchTime.now().uptimeNanoseconds - start) / 1e6
    usleep(warmup ? 1_500_000 : 450_000)
    return elapsed
}

let binaries = Array(CommandLine.arguments.dropFirst())
guard !binaries.isEmpty else { print("Expected a RexaDB executable path"); exit(2) }
let fm = FileManager.default
let home = fm.temporaryDirectory.appendingPathComponent(UUID().uuidString)
try fm.createDirectory(at: home, withIntermediateDirectories: false)
defer { try? fm.removeItem(at: home) }
var samples = Array(repeating: [Double](), count: binaries.count)
for round in 0...11 {
    for index in binaries.indices {
        let i = (index + round) % binaries.count
        let ms = try launch(binaries[i], home, warmup: round == 0)
        if round > 0 { samples[i].append(ms) }
    }
}
for (i, binary) in binaries.enumerated() {
    let times = samples[i].sorted()
    print(binary, "ms", samples[i].map { Int($0.rounded()) })
    print(String(format: "min %.1f median %.1f max %.1f", times[0], times[5], times[10]))
}
