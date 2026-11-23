// A session (AGL-083, D14): its past and the live answer, with basic
// Markdown; the message typed or spoken, its text editable before it is
// sent; stop; the plane's questions.

import AglKit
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
        .safeAreaInset(edge: .top) {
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
        .safeAreaInset(edge: .bottom) {
            InputBar(typing: $typing)
        }
        .sheet(item: $model.question) { question in
            QuestionView(question: question)
                .presentationDetents([.medium])
                .interactiveDismissDisabled()
        }
    }
}

/// The message: typed or spoken, then sent; stop while a turn runs.
struct InputBar: View {
    @Environment(AppModel.self) private var model
    var typing: FocusState<Bool>.Binding

    var body: some View {
        @Bindable var model = model
        HStack(alignment: .bottom, spacing: 8) {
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
                TextField("Message", text: $model.draft, axis: .vertical)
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
            } else {
                Button {
                    Task { await model.send() }
                } label: {
                    Image(systemName: "arrow.up.circle.fill").font(.title)
                }
                .disabled(model.draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                          || model.status != .online)
                .accessibilityLabel(Text("Send"))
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
                .font(.footnote)
                .foregroundStyle(.secondary)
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
