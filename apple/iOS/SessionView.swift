// A session (AGL-083, D14; AGL-173, D7, D8): its past and the live answer,
// with basic Markdown; the row of its Function, context and phase; the
// message typed, spoken or with photos, or one of the REPL's commands; the
// run's inbox; stop; the plane's questions.

import AglKit
import PhotosUI
import SwiftUI

struct SessionView: View {
    @Environment(AppModel.self) private var model
    @FocusState private var typing: Bool

    var body: some View {
        @Bindable var model = model
        ScrollViewReader { scroll in
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 12) {
                    ForEach(model.conversation.rows) { row in
                        RowView(row: row).id(row.id)
                    }
                    if model.busy {
                        ProgressView().padding(.leading, 4).id(Int.max)
                    }
                }
                .padding()
            }
            .defaultScrollAnchor(.bottom)
            .onChange(of: model.conversation) {
                withAnimation {
                    if model.busy {
                        scroll.scrollTo(Int.max, anchor: .bottom)
                    } else if let last = model.conversation.rows.last?.id {
                        scroll.scrollTo(last, anchor: .bottom)
                    }
                }
            }
        }
        .navigationTitle(model.session?.title ?? "")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .topBarTrailing) { CommandsMenu() }
        }
        .safeAreaInset(edge: .top) {
            VStack(spacing: 0) {
                StatusRow()
                if case let .failed(text) = model.status {
                HStack {
                    Label(text, systemImage: "exclamationmark.triangle")
                        .font(.footnote)
                        .foregroundStyle(.red)
                    Spacer()
                    Button("Try again") { Task { await model.resume() } }
                        .font(.footnote)
                }
                .padding(.horizontal)
                .padding(.vertical, 6)
                .background(.bar)
                }
            }
        }
        .safeAreaInset(edge: .bottom) {
            InputBar(typing: $typing)
        }
        .sheet(item: $model.question) { question in
            QuestionView(question: question)
                .presentationDetents([.medium])
                .interactiveDismissDisabled()
        }
        .sheet(isPresented: $model.showingInbox) {
            InboxView().presentationDetents([.medium, .large])
        }
        .confirmationDialog(
            "Other sessions are running",
            isPresented: Binding(get: { model.warning != nil }, set: { if !$0 { model.warning = nil } }),
            titleVisibility: .visible,
            presenting: model.warning
        ) { _ in
            Button("Send anyway") { Task { await model.send(anyway: true) } }
            Button("Cancel", role: .cancel) { model.warning = nil }
        } message: { warning in
            Text("\(warning.others.joined(separator: ", ")) runs on the engine now. Two sessions at once push each other's context out of its cache, and each waits for the other.")
        }
        .confirmationDialog(
            "Remove this memory?",
            isPresented: Binding(get: { model.removing != nil }, set: { if !$0 { model.removing = nil } }),
            titleVisibility: .visible,
            presenting: model.removing
        ) { name in
            Button("Remove \(name)", role: .destructive) { Task { await model.remove(name) } }
        }
    }
}

/// The row of the session: its Function, its context, what the turn does
/// (AGL-139; AGL-173 D7).
struct StatusRow: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        if let opened = model.opened {
            HStack(spacing: 8) {
                Text(opened.function)
                if let total = model.contextTotal {
                    Text(verbatim: "\(tokens(model.contextUsed ?? 0))/\(tokens(total))")
                        .monospacedDigit()
                }
                Text("think: \(levelText(model.reasoning))")
                Spacer()
                if let phase = model.phase {
                    Text(phaseText(phase))
                }
                if model.inboxCount > 0 {
                    Button {
                        Task { await model.openInbox() }
                    } label: {
                        Label("\(model.inboxCount)", systemImage: "tray.full")
                    }
                    .accessibilityLabel(Text("Inbox: \(model.inboxCount)"))
                }
            }
            .font(.caption)
            .foregroundStyle(.secondary)
            .lineLimit(1)
            .padding(.horizontal)
            .padding(.vertical, 4)
            .background(.bar)
        }
    }
}

/// A count of tokens, short: 5123 is 5.1k.
func tokens(_ count: Int) -> String {
    count < 1000 ? "\(count)" : String(format: "%.1fk", Double(count) / 1000)
}

/// What a turn does, in the app's language.
func phaseText(_ phase: Phase) -> String {
    switch phase {
    case .ready: return ""
    case .startingServer: return String(localized: "starting the server")
    case .transcribing: return String(localized: "transcribing")
    case .prefill: return String(localized: "reading")
    case .thinking: return String(localized: "thinking")
    case .writing: return String(localized: "writing")
    case let .running(tool): return String(localized: "running \(tool)")
    case .compacting: return String(localized: "compacting")
    case let .retry(attempt, max): return String(localized: "retry \(attempt)/\(max)")
    }
}

/// The REPL's commands of a session (AGL-173, D7), as the menu of the
/// toolbar: each runs as if typed.
struct CommandsMenu: View {
    @Environment(AppModel.self) private var model
    @State private var renaming = false
    @State private var remembering = false
    @State private var showing = false
    @State private var name = ""
    @State private var text = ""

    var body: some View {
        @Bindable var model = model
        Menu {
            Button("New session", systemImage: "plus.bubble") { Task { await model.run("/new") } }
            Button("Rename…", systemImage: "pencil") { name = model.session?.title ?? ""; renaming = true }
            Button("Compact the context", systemImage: "arrow.down.right.and.arrow.up.left") {
                Task { await model.run("/compact") }
            }
            Picker(selection: Binding(get: { model.reasoning }, set: { model.setReasoning($0) })) {
                Text(levelText(nil)).tag(String?.none)
                ForEach(Slash.levels, id: \.self) { level in
                    Text(levelText(level)).tag(String?.some(level))
                }
            } label: {
                Label("Reasoning", systemImage: "brain")
            }
            .pickerStyle(.menu)
            Section("Memory") {
                Button("List", systemImage: "list.bullet") { Task { await model.run("/memory list") } }
                Button("Show…", systemImage: "doc.text.magnifyingglass") { name = ""; showing = true }
                Button("Remember…", systemImage: "brain.head.profile") { name = ""; text = ""; remembering = true }
            }
            Toggle("Voice sends at once", isOn: $model.voiceSendsAtOnce)
            Button("Inbox", systemImage: "tray") { Task { await model.openInbox() } }
        } label: {
            Image(systemName: "slash.circle")
        }
        .accessibilityLabel(Text("Commands"))
        .disabled(model.status != .online)
        .alert("Rename the session", isPresented: $renaming) {
            TextField("Name", text: $name)
            Button("Rename") { Task { await model.run("/rename \(name)") } }
            Button("Cancel", role: .cancel) {}
        }
        .alert("Show a memory", isPresented: $showing) {
            TextField("Name", text: $name)
            Button("Show") { Task { await model.run("/memory show \(name)") } }
            Button("Cancel", role: .cancel) {}
        }
        .alert("Remember", isPresented: $remembering) {
            TextField("Name", text: $name)
            TextField("Text", text: $text)
            Button("Remember") { Task { await model.run("/remember \(name) | \(text)") } }
            Button("Cancel", role: .cancel) {}
        }
    }
}

/// The run's inbox: the messages sent while the turn runs, which enter it
/// at its next step (AGL-145; AGL-173 D7).
struct InboxView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        NavigationStack {
            List {
                ForEach(model.inbox) { message in
                    Text(message.text)
                }
                .onDelete { offsets in
                    let ids = offsets.map { model.inbox[$0].id }
                    Task { for id in ids { await model.unqueue(.one(id: id)) } }
                }
            }
            .overlay {
                if model.inbox.isEmpty { Text("The inbox is empty.").foregroundStyle(.secondary) }
            }
            .navigationTitle("Inbox")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .topBarLeading) {
                    Button("Clear", role: .destructive) { Task { await model.unqueue(.all) } }
                        .disabled(model.inbox.isEmpty)
                }
                ToolbarItem(placement: .topBarTrailing) {
                    Button("Done") { dismiss() }
                }
            }
        }
    }
}

/// The message: typed, spoken or with photos, then sent; a message sent
/// while a turn runs waits in its inbox; stop while a turn runs.
struct InputBar: View {
    @Environment(AppModel.self) private var model
    var typing: FocusState<Bool>.Binding
    @State private var picked: [PhotosPickerItem] = []

    var body: some View {
        @Bindable var model = model
        VStack(spacing: 6) {
        if !model.attachments.isEmpty {
            ScrollView(.horizontal, showsIndicators: false) {
                HStack {
                    ForEach(model.attachments, id: \.number) { attached in
                        Button {
                            model.detach(attached)
                        } label: {
                            Label("Image#\(attached.number)", systemImage: "xmark.circle.fill")
                                .font(.caption)
                        }
                        .buttonStyle(.bordered)
                    }
                }
            }
        }
        HStack(alignment: .bottom, spacing: 8) {
            PhotosPicker(selection: $picked, matching: .images) {
                Image(systemName: "photo.on.rectangle").font(.title2)
            }
            .disabled(model.status != .online || model.session == nil)
            .accessibilityLabel(Text("Attach a photo"))
            .onChange(of: picked) { _, items in
                guard !items.isEmpty else { return }
                picked = []
                Task {
                    for item in items {
                        if let data = try? await item.loadTransferable(type: Data.self) {
                            model.attach(photo: data)
                        }
                    }
                }
            }

            Button {
                Task { await model.toggleRecording() }
            } label: {
                Image(systemName: model.recording ? "stop.circle.fill" : "mic.circle")
                    .font(.title)
                    .foregroundStyle(model.recording ? Color.red : Color.accentColor)
            }
            .disabled(model.transcribing || model.status != .online)
            .accessibilityLabel(model.recording ? Text("Stop recording") : Text("Record a voice message"))

            if model.transcribing {
                ProgressView().frame(maxWidth: .infinity)
            } else {
                TextField("Message or /command", text: $model.draft, axis: .vertical)
                    .lineLimit(1...6)
                    .textFieldStyle(.roundedBorder)
                    .focused(typing)
            }

            if model.busy {
                Button {
                    Task { await model.stop() }
                } label: {
                    Image(systemName: "stop.fill").font(.title2)
                }
                .accessibilityLabel(Text("Stop"))
            }
            if !model.busy || !model.draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                Button {
                    Task { await model.send() }
                } label: {
                    Image(systemName: "arrow.up.circle.fill").font(.title)
                }
                .disabled((model.draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                           && model.attachments.isEmpty)
                          || model.status != .online)
                .accessibilityLabel(Text("Send"))
            }
        }
        }
        .padding(.horizontal)
        .padding(.vertical, 8)
        .background(.bar)
    }
}

struct RowView: View {
    let row: Conversation.Row

    var body: some View {
        switch row.who {
        case .you:
            HStack {
                Spacer(minLength: 40)
                Text(row.text)
                    .padding(10)
                    .background(Color.accentColor.opacity(0.15), in: RoundedRectangle(cornerRadius: 12))
                    .textSelection(.enabled)
            }
        case .agent:
            Text(markdown(row.text))
                .textSelection(.enabled)
        case .steps:
            StepsView(steps: row.steps)
        case let .note(note):
            Text(noteText(note))
                .font(note.isCommand ? .footnote.monospaced() : .footnote)
                .foregroundStyle(note.failed ? AnyShapeStyle(Color.red) : AnyShapeStyle(.secondary))
                .textSelection(.enabled)
        }
    }
}

/// The calls between two texts, folded.
struct StepsView: View {
    let steps: [Conversation.Step]
    @State private var open = false

    var body: some View {
        DisclosureGroup(isExpanded: $open) {
            VStack(alignment: .leading, spacing: 8) {
                ForEach(steps) { step in
                    VStack(alignment: .leading, spacing: 2) {
                        Text(verbatim: "→ \(step.tool) \(step.argument)")
                            .font(.caption.monospaced())
                        if let output = step.output, !output.isEmpty {
                            Text(output)
                                .font(.caption2.monospaced())
                                .foregroundStyle(step.failed ? AnyShapeStyle(Color.red) : AnyShapeStyle(.secondary))
                                .lineLimit(20)
                        }
                    }
                }
            }
            .padding(.top, 4)
        } label: {
            Text("Calls: \(steps.count) · \(steps.last?.tool ?? "")")
                .font(.caption)
                .foregroundStyle(.secondary)
        }
    }
}

struct QuestionView: View {
    @Environment(AppModel.self) private var model
    let question: AppModel.Question
    @State private var line = ""

    var body: some View {
        VStack(spacing: 16) {
            Text(question.text)
                .font(.headline)
                .multilineTextAlignment(.center)
            switch question.ask {
            case .yes:
                HStack(spacing: 24) {
                    Button("No", role: .cancel) { Task { await model.answer("no") } }
                    Button("Yes") { Task { await model.answer("yes") } }
                        .buttonStyle(.borderedProminent)
                }
            case .line:
                TextField("Your answer", text: $line)
                    .textFieldStyle(.roundedBorder)
                HStack(spacing: 24) {
                    Button("No answer", role: .cancel) { Task { await model.answer(nil) } }
                    Button("Answer") { Task { await model.answer(line) } }
                        .buttonStyle(.borderedProminent)
                }
            }
        }
        .padding()
    }
}

/// A note, in the app's language.
func noteText(_ note: Conversation.Note) -> String {
    switch note {
    case .stopped:
        return String(localized: "stopped")
    case let .stoppedFor(reason, why):
        return why ?? String(localized: "stopped: \(reasonText(reason))")
    case .cutOff:
        return String(localized: "a generation was cut off at its token budget")
    case let .error(text):
        return text
    case let .wake(flow, text):
        return String(localized: "wake from `\(flow)`: \(text)")
    case let .system(text, _):
        return text
    case .entered:
        return String(localized: "the message entered the running turn")
    case .compacted:
        return String(localized: "the context was compacted")
    case let .command(line, output, _):
        return output.map { "\(line)\n\($0)" } ?? line
    case let .told(text, _):
        return text
    }
}

func reasonText(_ reason: StopReason) -> String {
    switch reason {
    case .stepLimit: return String(localized: "the step limit")
    case .contextFull: return String(localized: "the context is full")
    case .serverError: return String(localized: "a server error")
    case .interrupted: return String(localized: "interrupted")
    case .stirLimit: return String(localized: "the stir limit")
    }
}

extension Conversation.Note {
    /// A failure, drawn in red.
    var failed: Bool {
        switch self {
        case .error: return true
        case let .system(_, failed), let .told(_, failed), let .command(_, _, failed): return failed
        default: return false
        }
    }

    /// A command and its lines, drawn as the terminal's.
    var isCommand: Bool {
        switch self {
        case .command, .told: return true
        default: return false
        }
    }
}
