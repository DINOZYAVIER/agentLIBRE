// The watch app (AGL-083, D1, D14): a remote. One button speaks to the
// session last opened on the iPhone (D24); the transcript and the last
// answer are shown, asked of the iPhone again when the app opens and by
// a refresh (D25). The watch reaches the computer through the iPhone (D3).

import SwiftUI

@main
struct AglWatchApp: App {
    @State private var model = WatchModel()
    @Environment(\.scenePhase) private var phase

    var body: some Scene {
        WindowGroup {
            WatchView()
                .environment(model)
        }
        .onChange(of: phase) { _, phase in
            if phase == .active { model.refresh() }
        }
    }
}

struct WatchView: View {
    @Environment(WatchModel.self) private var model

    var body: some View {
        ScrollView {
            VStack(spacing: 10) {
                if let session = model.state.session {
                    Text(session)
                        .font(.caption2)
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                }
                Button {
                    model.toggleRecording()
                } label: {
                    Image(systemName: model.recording ? "stop.circle.fill" : "mic.circle.fill")
                        .font(.system(size: 52))
                        .foregroundStyle(model.recording ? Color.red : Color.accentColor)
                }
                .buttonStyle(.plain)
                .disabled(model.sending)
                .accessibilityLabel(model.recording ? Text("Stop recording") : Text("Speak"))

                if model.sending {
                    Label("Sent to the iPhone", systemImage: "iphone")
                        .font(.footnote)
                        .foregroundStyle(.secondary)
                } else if model.state.busy {
                    HStack(spacing: 6) {
                        ProgressView().frame(width: 16, height: 16)
                        Text("Thinking…").font(.footnote)
                    }
                    .foregroundStyle(.secondary)
                }
                if let error = model.state.error {
                    Text(error)
                        .font(.footnote)
                        .foregroundStyle(.red)
                }
                if let message = model.state.message {
                    Text(message)
                        .font(.footnote)
                        .foregroundStyle(.secondary)
                        .frame(maxWidth: .infinity, alignment: .trailing)
                        .multilineTextAlignment(.trailing)
                }
                if let answer = model.state.answer {
                    Text(markdown(answer))
                        .font(.body)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
                Button {
                    model.refresh()
                } label: {
                    Label("Refresh", systemImage: "arrow.clockwise")
                }
                .disabled(model.refreshing)
            }
        }
    }
}
