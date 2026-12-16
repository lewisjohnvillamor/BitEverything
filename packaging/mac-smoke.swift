// Run on a disposable macOS runner in a logged-in graphical session.
import Foundation
import CoreGraphics

let app = Process()
app.executableURL = URL(fileURLWithPath: CommandLine.arguments[1])
app.arguments = ["--quick"]
let home = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
try FileManager.default.createDirectory(at: home, withIntermediateDirectories: true)
var env = ProcessInfo.processInfo.environment
env["HOME"] = home.path
env["CFFIXED_USER_HOME"] = home.path
app.environment = env
try app.run()
defer { if app.isRunning { app.terminate() } }
var found = false
for _ in 0..<150 {
    Thread.sleep(forTimeInterval: 0.1)
    guard app.isRunning else { break }
    let windows = CGWindowListCopyWindowInfo([.optionOnScreenOnly], kCGNullWindowID) as? [[String:Any]] ?? []
    for window in windows {
        guard (window[kCGWindowOwnerPID as String] as? NSNumber)?.int32Value == app.processIdentifier,
              let bounds = window[kCGWindowBounds as String] as? [String:NSNumber],
              let width = bounds["Width"]?.intValue,
              (640...700).contains(width) else { continue }
        found = true
        print("Native quick search window visible at width \(width)")
    }
    if found { break }
}
guard found else { fatalError("No quick search window appeared") }
