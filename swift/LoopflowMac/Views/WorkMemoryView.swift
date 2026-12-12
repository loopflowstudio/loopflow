import LoopflowDesign
import Loopflow
import SwiftUI

/// Memory for one Work Page: its own notes and those it inherits.
struct WorkMemoryButton: View {
    let work: Work
    /// The repository at the root of the Work's lineage.
    let repository: WorkId
    let query: RegistryQuery
    var closed: () -> Void = {}

    @State private var isPresented = false

    var body: some View {
        Button { isPresented = true } label: {
            Image(systemName: "note.text")
                .font(Typography.meta)
                .frame(width: HitTarget.minimum, height: HitTarget.minimum)
        }
            .buttonStyle(LoopflowButtonStyle(.quiet))
            .fixedSize()
            .accessibilityLabel("Memory")
            .help("Memory for \(work.title)")
            .accessibilityIdentifier("work-memory")
            .background {
                Color.clear.sheet(isPresented: $isPresented, onDismiss: closed) {
                    WorkMemorySheet(work: work, repository: repository, query: query)
                }
            }
    }
}

/// Memory is read in a checkout, so the sheet finds the repository's first.
private struct WorkMemorySheet: View {
    let work: Work
    let repository: WorkId
    let query: RegistryQuery

    @Environment(\.dismiss) private var dismiss
    @State private var directory: String?
    @State private var failure: String?

    var body: some View {
        if let directory {
            WorkMemoryView(directory: directory, target: work.isRepository ? .repository : .task(work.id.rawValue),
                           name: work.title, query: query)
        } else {
            VStack(spacing: Spacing.md) {
                if let failure {
                    FailureLine("Memory did not load.", machine: failure) { Button("Done") { dismiss() } }
                } else {
                    MemoryLoading()
                }
            }
            .padding(Spacing.xl)
            .frame(width: 550, height: 460)
            .task {
                do { directory = try await query.repositoryPath(repository.rawValue) } catch {
                    failure = error.localizedDescription
                }
            }
        }
    }
}

struct WorkMemoryView: View {
    private struct Draft {
        let entryID: String?
        var body: String

        init(_ entry: WorkMemoryEntry? = nil) {
            entryID = entry?.id
            body = entry?.body ?? ""
        }
    }

    let directory: String
    let target: MemoryTarget
    let name: String
    let query: RegistryQuery

    @Environment(\.dismiss) private var dismiss
    @Environment(\.palette) private var palette
    @State private var reading: Reading<WorkMemoryReading> = .loading
    @State private var subscription: LineSubscription?
    @State private var observation = UUID()
    @State private var readingID = UUID().uuidString
    @State private var checkpoint = 0
    @State private var filter = ""
    @State private var draft: Draft?
    @State private var saving = false
    @State private var pending: PendingChanges
    @State private var notices = NoticeCenter()

    init(directory: String, target: MemoryTarget, name: String, query: RegistryQuery) {
        self.directory = directory
        self.target = target
        self.name = name
        self.query = query
        _pending = State(initialValue: PendingChanges(send: { try await query.change($0, requestID: $1) }))
    }

    private var canWrite: Bool { reading.current != nil && pending.acceptsChanges }

    var body: some View {
        VStack(alignment: .leading, spacing: Spacing.md) {
            HStack {
                Text("Memory").font(Typography.lede)
                Text(name).font(Typography.meta).foregroundStyle(palette.textSecondary).lineLimit(1)
                Spacer()
                if draft == nil {
                    Button("Add note", systemImage: "plus") { draft = Draft() }
                        .buttonStyle(LoopflowButtonStyle(.accent))
                        .disabled(!canWrite || saving)
                }
                Button("Done") { dismiss() }
                    .buttonStyle(LoopflowButtonStyle())
                    .keyboardShortcut(.cancelAction)
            }
            if let failure = reading.failure {
                FailureLine("Memory did not load.", machine: failure) {
                    Button("Retry") { observation = UUID() }
                }
            }
            if let value = reading.value {
                deliveryStatus(value)
                if let editing = Binding($draft) { editor(editing, reading: value) }
                SearchBox {
                    TextField("Search notes", text: $filter).textFieldStyle(.plain)
                        .accessibilityIdentifier("work-memory-search")
                }
                ScrollView {
                    notes(value)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
            } else if reading.isLoading {
                MemoryLoading()
            }
        }
        .padding(Spacing.xl)
        .frame(minWidth: 550, idealWidth: 620, minHeight: 460, idealHeight: 560)
        .background(palette.background)
        .foregroundStyle(palette.text)
        .overlay(alignment: .bottom) { NoticeView(center: notices) }
        .task(id: observation) { await observe() }
    }

    private func observe() async {
        let id = observation
        let key = UUID().uuidString
        readingID = key
        pending.report(to: notices)
        var opened: LineSubscription?
        do {
            let args = MemoryListArgs(target: target, local: false, retired: false)
            let stream = try query.watchMemory(directory: directory, args: args)
            opened = stream
            subscription = stream
            for try await line in stream.lines {
                guard !Task.isCancelled, observation == id else { break }
                let frame = try JSONDecoder().decode(SubscriptionFrame<WorkMemoryReading>.self, from: line)
                if let value = frame.body {
                    reading = .available(value, readAt: frame.readAt)
                    pending.read(key, reading)
                    pending.linkReturned()
                } else if let message = frame.unavailable {
                    reading = reading.failed(message)
                }
            }
            if !Task.isCancelled, observation == id {
                reading = reading.failed("The memory subscription ended.")
            }
        } catch {
            if !Task.isCancelled, observation == id { reading = reading.failed(error.localizedDescription) }
        }
        if readingID == key { subscription = nil }
        pending.ended(key)
        await opened?.cancel()
    }

    private func deliveryStatus(_ value: WorkMemoryReading) -> some View {
        VStack(alignment: .leading, spacing: Spacing.xs) {
            if let error = value.planError {
                FailureLine("Memory delivery status did not load.", machine: error)
            }
            if let hub = value.hub, hub.unsent > 0 || hub.error != nil || hub.notTaken != nil {
                Text(hub.line)
                    .help(hub.error ?? hub.notTaken?.reason ?? "Changes are saved on this Machine and waiting to sync.")
            }
        }
        .font(Typography.meta)
        .foregroundStyle(palette.textSecondary)
    }

    private func sharing(_ reading: WorkMemoryReading) -> String {
        if let hub = reading.hub {
            return "Notes travel through hub \(hub.machine) and enter descendant agents’ prompts."
        }
        if reading.selected == nil || reading.planError != nil {
            return "Notes travel through the configured hub and enter descendant agents’ prompts."
        }
        return "Notes stay on this Machine and enter descendant agents’ prompts."
    }

    private func editor(_ editing: Binding<Draft>, reading: WorkMemoryReading) -> some View {
        VStack(alignment: .leading, spacing: Spacing.sm) {
            TextEditor(text: editing.body)
                .font(Typography.text)
                .scrollContentBackground(.hidden)
                .frame(height: 100)
                .padding(Spacing.xs)
                .background(fieldBackground)
                .accessibilityLabel("Note")
            Text(sharing(reading) + " Keep secrets out of memory.")
                .foregroundStyle(palette.textSecondary)
                .font(Typography.meta)
            HStack {
                Spacer()
                Button("Cancel") { draft = nil }.buttonStyle(LoopflowButtonStyle())
                Button("Save note") { submit(editing.wrappedValue) }
                    .buttonStyle(LoopflowButtonStyle(.accent))
                    .disabled(!canWrite || editing.wrappedValue.body.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            }
        }
    }

    private var fieldBackground: some View {
        let shape = RoundedRectangle(cornerRadius: CornerRadius.control)
        return shape.fill(palette.surface).overlay(shape.strokeBorder(palette.borderStrong))
    }

    @ViewBuilder private func notes(_ value: WorkMemoryReading) -> some View {
        let text = filter.trimmingCharacters(in: .whitespacesAndNewlines)
        let entries = value.entries.filter { entry in
            pending.memoryChange(id: entry.id, readAt: reading.readAt) != true &&
                (text.isEmpty || entry.body.localizedCaseInsensitiveContains(text))
        }
        if entries.isEmpty {
            let empty = value.selected == nil ? "No notes in this repository." : "No notes on this Work or its ancestors."
            Text(text.isEmpty ? empty : "No matching notes.").emptyLine()
        }
        LazyVStack(alignment: .leading, spacing: Spacing.md) {
            ForEach(entries) { entry in
                VStack(alignment: .leading, spacing: Spacing.xs) {
                    HStack {
                        let relation = value.isLocal(entry) ? "Local" : "Inherited"
                        Text(value.selected == nil ? entry.ownerName : "\(relation) · \(entry.ownerName)")
                            .font(Typography.meta)
                            .foregroundStyle(palette.textSecondary)
                        Spacer()
                        Menu("Actions") {
                            Button("Edit") { draft = Draft(entry) }
                            if !entry.owner.isRepository {
                                Button("Promote to parent") {
                                    write(.memoryPromote(directory: directory, id: entry.id, target: .ambient),
                                          id: entry.id, verb: "promoted")
                                }
                            }
                            Button("Retire") {
                                write(.memoryRetire(directory: directory, id: entry.id),
                                      id: entry.id, verb: "retired", retiring: true)
                            }
                        }
                        .menuStyle(.borderlessButton)
                        .fixedSize()
                        .disabled(!canWrite || saving || draft != nil ||
                                  pending.memoryChange(id: entry.id, readAt: reading.readAt) != nil)
                        .accessibilityLabel("Actions for \(entry.ownerName) note")
                    }
                    Text(entry.body).font(Typography.text).textSelection(.enabled)
                    Divider()
                }
                .accessibilityIdentifier("work-memory-entry-\(entry.id)")
            }
        }
    }

    private func submit(_ submitted: Draft) {
        let update: ServedWrite
        if let id = submitted.entryID {
            update = .memoryEdit(directory: directory, id: id, body: submitted.body)
        } else {
            update = .memoryAdd(directory: directory, target: target, body: submitted.body)
        }
        saving = true
        draft = nil
        write(update, id: submitted.entryID, verb: "saved", submitted: submitted)
    }

    private func write(_ update: ServedWrite, id: String?, verb: String, retiring: Bool = false, submitted: Draft? = nil) {
        pending.make(.memory(id: id, retiring: retiring), subject: "Note", verb: verb, write: update,
                     notices: notices, show: nil, answered: {
            if submitted != nil { saving = false }
            checkpoint += 1
            subscription?.checkpoint(checkpoint)
        }, refused: {
            if let submitted {
                saving = false
                draft = submitted
            }
        })
    }
}

private struct MemoryLoading: View {
    @State private var showProgress = false

    var body: some View {
        Group {
            if showProgress { ProgressView("Reading memory…") }
            else { Color.clear }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .task {
            try? await Task.sleep(for: .milliseconds(180))
            if !Task.isCancelled { showProgress = true }
        }
    }
}
