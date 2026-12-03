// The watch app (AGL-083, D1, D14; AGL-173, D9): a remote. One button
// speaks to the session chosen on the watch, or to the one last opened on
// the iPhone (D24); the transcript and the last answer are shown, asked of
// the iPhone again when the app opens and by a refresh (D25); stop; a
// plane's yes/no question. The watch reaches the computer through the
// iPhone (D3).

import SwiftUI

@main
struct AglWatchApp: App {
    @State private var model = WatchModel()
    @Environment(\.scenePhase) private var phase

    var body: some Scene {
        WindowGroup {
            NavigationStack {
                WatchView()
            }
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
        @Bindable var model = model
        ScrollView {
            VStack(spacing: 10) {
                NavigationLink {
                    WatchSessionsView()
                } label: {
                    HStack {
                        Text(model.state.session ?? String(localized: "Choose a session"))
                            .lineLimit(1)
                        Spacer()
                        Image(systemName: "chevron.right").foregroundStyle(.secondary)
                    }
                    .font(.footnote)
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
                    Button(role: .destructive) {
                        model.stop()
                    } label: {
                        Label("Stop", systemImage: "stop.fill")
                    }
                    .disabled(model.refreshing)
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
        .sheet(item: $model.question) { question in
            ScrollView {
                VStack(spacing: 12) {
                    Text(question.text)
                        .font(.footnote)
                        .multilineTextAlignment(.center)
                    Button("Yes") { model.answer(true) }
                        .buttonStyle(.borderedProminent)
                    Button("No", role: .cancel) { model.answer(false) }
                }
            }
        }
    }
}

/// The sessions the daemon holds; the one chosen is the voice's target
/// (AGL-173, D9).
struct WatchSessionsView: View {
    @Environment(WatchModel.self) private var model
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        List {
            ForEach(model.state.sessions) { session in
                Button {
                    model.choose(session)
                    dismiss()
                } label: {
                    HStack {
                        Text(session.title).lineLimit(2)
                        Spacer()
                        if session.busy {
                            ProgressView().frame(width: 14, height: 14)
                        }
                        if session.id == model.state.sessionID {
                            Image(systemName: "checkmark")
                        }
                    }
                }
            }
        }
        .overlay {
            if model.state.sessions.isEmpty {
                Text("No session is open on the computer.")
                    .font(.footnote)
                    .foregroundStyle(.secondary)
                    .multilineTextAlignment(.center)
            }
        }
        .navigationTitle("Sessions")
        .onAppear { model.refresh() }
    }
}
