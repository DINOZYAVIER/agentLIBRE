// The sessions the daemon holds, and the past ones (AGL-083, D14; AGL-173,
// D7, D8): one opened, with `open` and `resume` (D9); a session that runs
// is marked.

import AglKit
import SwiftUI

struct SessionsView: View {
    @Environment(AppModel.self) private var model
    @State private var opened: String?

    var body: some View {
        List {
            if case let .failed(text) = model.status {
                Section {
                    Label(text, systemImage: "exclamationmark.triangle")
                        .foregroundStyle(.red)
                    Button("Try again") { Task { await model.resume() } }
                }
            }
            Section {
                ForEach(model.sessions) { info in
                    Button {
                        Task {
                            await model.open(info)
                            if model.session?.id == info.id { opened = info.id }
                        }
                    } label: {
                        SessionRow(info: info)
                    }
                    .foregroundStyle(.primary)
                }
            } header: {
                Text("Open")
            } footer: {
                if model.sessions.isEmpty && model.status == .online {
                    Text("No session is open on the computer.")
                }
            }
            if !model.past.isEmpty {
                Section("Past") {
                    ForEach(model.past) { past in
                        Button {
                            Task {
                                await model.open(past)
                                if model.session?.id == past.id { opened = past.id }
                            }
                        } label: {
                            PastRow(past: past)
                        }
                        .foregroundStyle(.primary)
                    }
                }
            }
        }
        .navigationTitle("Sessions")
        .navigationDestination(item: $opened) { _ in
            SessionView()
        }
        .refreshable { await model.refresh() }
        .toolbar {
            ToolbarItem(placement: .topBarLeading) {
                StatusDot(status: model.status)
            }
            ToolbarItem(placement: .topBarTrailing) {
                Menu {
                    Button("Forget this computer", role: .destructive) { model.unpair() }
                } label: {
                    Image(systemName: "ellipsis.circle")
                }
            }
        }
        .onChange(of: opened) { was, now in
            // Back from the session: the app no longer holds it.
            if was != nil, now == nil { Task { await model.leave() } }
        }
        .onChange(of: model.session?.id) { _, id in
            // Reopened by the app as it comes back: the session is shown.
            if id != nil, opened == nil { opened = id }
        }
    }
}

struct SessionRow: View {
    let info: SessionInfo

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack {
                Text(info.name ?? info.id).font(.headline)
                if info.busy {
                    ProgressView().controlSize(.small)
                    Text("running").font(.caption).foregroundStyle(.orange)
                }
            }
            Text(info.workspace)
                .font(.caption)
                .foregroundStyle(.secondary)
                .lineLimit(1)
                .truncationMode(.head)
            HStack(spacing: 8) {
                Text(info.function)
                if let plane = info.plane { Text(plane) }
            }
            .font(.caption2)
            .foregroundStyle(.secondary)
        }
    }
}

struct PastRow: View {
    let past: PastSession

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(past.name ?? past.first).font(.headline).lineLimit(1)
            if past.name != nil {
                Text(past.first).font(.caption).lineLimit(1)
            }
            HStack(spacing: 8) {
                Text(past.time)
                if let plane = past.plane { Text(plane) }
                Text(past.workspace).lineLimit(1).truncationMode(.head)
            }
            .font(.caption2)
            .foregroundStyle(.secondary)
        }
    }
}

struct StatusDot: View {
    let status: AppModel.Status

    var body: some View {
        switch status {
        case .online: Image(systemName: "circle.fill").foregroundStyle(.green).accessibilityLabel("Connected")
        case .connecting: ProgressView().controlSize(.small)
        case .offline, .failed: Image(systemName: "circle.fill").foregroundStyle(.red).accessibilityLabel("Offline")
        }
    }
}
