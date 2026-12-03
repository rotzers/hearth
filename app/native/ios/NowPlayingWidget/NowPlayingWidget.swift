// Now-playing home-screen and lock-screen widget (WidgetKit, iOS 17+).
//
// State is written by the app through home_widget into the shared App Group
// (lib/src/widget_publisher.dart). Buttons run TransportIntent, an AudioPlaybackIntent, which
// iOS executes inside the app's process, where the audio engine lives.

import AppIntents
import SwiftUI
import WidgetKit

let wavelineAppGroup = "group.dev.waveline.waveline"

struct NowPlayingEntry: TimelineEntry {
    let date: Date
    let title: String
    let artist: String
    let line: String
    let playing: Bool
    let art: UIImage?

    static let placeholder = NowPlayingEntry(
        date: .now, title: "Song title", artist: "Artist", line: "", playing: true, art: nil)

    static func load() -> NowPlayingEntry {
        let d = UserDefaults(suiteName: wavelineAppGroup)
        let art = d?.string(forKey: "art").flatMap { path -> UIImage? in
            guard FileManager.default.fileExists(atPath: path) else { return nil }
            return UIImage(contentsOfFile: path)
        }
        return NowPlayingEntry(
            date: .now,
            title: d?.string(forKey: "title") ?? "",
            artist: d?.string(forKey: "artist") ?? "",
            line: d?.string(forKey: "line") ?? "",
            playing: d?.bool(forKey: "playing") ?? false,
            art: art)
    }
}

struct NowPlayingProvider: TimelineProvider {
    func placeholder(in context: Context) -> NowPlayingEntry { .placeholder }

    func getSnapshot(in context: Context, completion: @escaping (NowPlayingEntry) -> Void) {
        completion(context.isPreview ? .placeholder : .load())
    }

    // The app reloads the timeline on every change, so there is nothing to schedule.
    func getTimeline(in context: Context, completion: @escaping (Timeline<NowPlayingEntry>) -> Void) {
        completion(Timeline(entries: [.load()], policy: .never))
    }
}

struct TransportButton: View {
    let command: Int32
    let symbol: String
    let label: String

    var body: some View {
        Button(intent: TransportIntent(command: command)) {
            Image(systemName: symbol)
                .font(.title3)
                .frame(width: 36, height: 36)
        }
        .buttonStyle(.plain)
        .accessibilityLabel(label)
    }
}

struct NowPlayingView: View {
    @Environment(\.widgetFamily) private var family
    let entry: NowPlayingEntry

    private var cover: some View {
        Group {
            if let art = entry.art {
                Image(uiImage: art).resizable().scaledToFill()
            } else {
                Image(systemName: "music.note")
                    .font(.title)
                    .foregroundStyle(.secondary)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .background(.quaternary)
            }
        }
    }

    private var controls: some View {
        HStack(spacing: 4) {
            TransportButton(command: 4, symbol: "backward.fill", label: "Previous track")
            TransportButton(
                command: 0, symbol: entry.playing ? "pause.fill" : "play.fill",
                label: entry.playing ? "Pause" : "Play")
            TransportButton(command: 3, symbol: "forward.fill", label: "Next track")
        }
    }

    private var text: some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(entry.title.isEmpty ? "Nothing playing" : entry.title)
                .font(.headline).lineLimit(1)
            if !entry.artist.isEmpty {
                Text(entry.artist).font(.subheadline).foregroundStyle(.secondary).lineLimit(1)
            }
            if !entry.line.isEmpty {
                Text(entry.line).font(.footnote.italic()).foregroundStyle(.tint).lineLimit(2)
            }
        }
    }

    var body: some View {
        switch family {
        case .accessoryRectangular:
            // Lock screen: the lyric line if there is one, otherwise title and artist.
            VStack(alignment: .leading) {
                Text(entry.line.isEmpty ? entry.title : entry.line).font(.headline).lineLimit(2)
                Text(entry.line.isEmpty ? entry.artist : entry.title).font(.caption).lineLimit(1)
            }
        case .systemSmall:
            VStack(alignment: .leading, spacing: 6) {
                cover.frame(width: 56, height: 56).clipShape(RoundedRectangle(cornerRadius: 10))
                text
                Spacer(minLength: 0)
                controls
            }
        default:
            HStack(spacing: 12) {
                cover.frame(width: 96, height: 96).clipShape(RoundedRectangle(cornerRadius: 14))
                VStack(alignment: .leading, spacing: 8) {
                    text
                    Spacer(minLength: 0)
                    controls
                }
                Spacer(minLength: 0)
            }
        }
    }
}

struct NowPlayingWidget: Widget {
    // Must match WidgetPublisher.iosKind in Dart.
    let kind = "NowPlayingWidget"

    var body: some WidgetConfiguration {
        StaticConfiguration(kind: kind, provider: NowPlayingProvider()) { entry in
            NowPlayingView(entry: entry)
                .containerBackground(.fill.tertiary, for: .widget)
                .widgetURL(URL(string: "waveline://now-playing"))
        }
        .configurationDisplayName("Now playing")
        .description("What's playing, with play/pause and skip.")
        .supportedFamilies([.systemSmall, .systemMedium, .accessoryRectangular])
    }
}

@main
struct WavelineWidgets: WidgetBundle {
    var body: some Widget {
        NowPlayingWidget()
    }
}
