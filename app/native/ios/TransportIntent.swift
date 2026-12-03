// Widget button action. Add this file to BOTH the Runner target and the NowPlayingWidget
// extension target.
//
// Because it is an AudioPlaybackIntent, iOS runs perform() in the app's process (launching it
// in the background if needed), where the Rust engine is linked. The engine's C entry point
// (app/rust/src/widget_ffi.rs) is looked up at run time: it exists in the app and is simply
// missing in the extension, so no bridging header or per-target build flag is needed. Flutter's
// own Dart <-> Rust calls find their symbols the same way.

import AppIntents
import Darwin
import WidgetKit

private typealias WavelineCommand = @convention(c) (Int32) -> Int32

/// `waveline_widget_command` from the Rust library, or nil outside the app process.
private func wavelineCommand() -> WavelineCommand? {
    guard let process = dlopen(nil, RTLD_NOW),
          let symbol = dlsym(process, "waveline_widget_command")
    else { return nil }
    return unsafeBitCast(symbol, to: WavelineCommand.self)
}

struct TransportIntent: AudioPlaybackIntent {
    static var title: LocalizedStringResource = "Control playback"
    static var isDiscoverable: Bool = false

    /// 0 toggle, 1 play, 2 pause, 3 next, 4 previous (see app/rust/src/widget_ffi.rs).
    @Parameter(title: "Command") var command: Int

    init() { command = 0 }
    init(command: Int32) { self.command = Int(command) }

    func perform() async throws -> some IntentResult {
        if let run = wavelineCommand() {
            // If iOS just launched the app for this tap, Flutter may still be opening the
            // engine; give it up to three seconds.
            for _ in 0..<30 {
                if run(Int32(command)) == 1 { break }
                try await Task.sleep(nanoseconds: 100_000_000)
            }
        }
        // The app republishes state a moment later; reloading now makes the button respond
        // immediately.
        WidgetCenter.shared.reloadTimelines(ofKind: "NowPlayingWidget")
        return .result()
    }
}
