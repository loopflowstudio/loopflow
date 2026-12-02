import Loopflow
import SwiftUI

/// Open the same editor from the repository workspace and the Portfolio's Wave detail.
struct WorkMemoryButton: View {
    let directory: String
    let target: MemoryTarget
    let name: String
    let query: RegistryQuery

    @State private var isPresented = false

    var body: some View {
        Button("Memory", systemImage: "note.text") { isPresented = true }
            .help("Memory for \(name)")
            .accessibilityIdentifier("work-memory")
            .background {
                Color.clear.sheet(isPresented: $isPresented) {
                    WorkMemoryView(directory: directory, target: target, name: name, query: query)
                }
            }
    }
}

struct WorkMemoryView: View {
    private struct Draft {
        let entryID: String?
        var title: String
        var body: String

        init(_ entry: WorkMemoryEntry? = nil) {
            entryID = entry?.id
            title = entry?.title ?? ""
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
                Text(reading.value.map { $0.ownerName($0.owner) } ?? name)
                    .font(Typography.meta).foregroundStyle(palette.textSecondary).lineLimit(1)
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
                if let editing = Binding($draft) { editor(editing, plan: value.plan) }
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
            if let git = value.plan?.git, needsAttention(git.standing) {
                carrierStatus(git.standing, name: "Git \(git.remote)")
            }
            if let hub = value.plan?.hub, needsAttention(hub.standing) {
                carrierStatus(hub.standing, name: "Hub \(hub.machine)")
            }
            ForEach(value.incomingNotices, id: \.self) { notice in
                Text(notice)
            }
            if value.unresolved > 0 {
                DisclosureGroup("Notes waiting for Work across this repository: \(value.unresolved)") {
                    ForEach(value.waitingFor, id: \.self) { Text($0).textSelection(.enabled) }
                }
            }
        }
        .font(Typography.meta)
        .foregroundStyle(palette.textSecondary)
    }

    private func needsAttention(_ standing: CarrierStanding) -> Bool {
        (standing.unsent.map { $0 > 0 } ?? true) || standing.error != nil || standing.notTaken != nil
    }

    private func carrierStatus(_ standing: CarrierStanding, name: String) -> some View {
        let status = standing.unsent == nil
            ? "Checking where shared notes travel."
            : "Changes are saved on this Machine and waiting to sync."
        return Text(standing.line(name))
            .help(standing.error ?? standing.notTaken?.reason ?? status)
    }

    private func sharing(_ plan: PlanCarriers?) -> String {
        let destinations = [plan?.git.map { "Git \($0.remote)" }, plan?.hub.map { "hub \($0.machine)" }].compactMap { $0 }
        if plan == nil {
            return "Notes travel through the repository’s Git remote and hub when configured, and enter descendant agents’ prompts."
        }
        if destinations.isEmpty {
            return "Notes stay on this Machine and enter descendant agents’ prompts."
        }
        return "Notes travel through \(destinations.joined(separator: " and ")) and enter descendant agents’ prompts."
    }

    private func editor(_ editing: Binding<Draft>, plan: PlanCarriers?) -> some View {
        VStack(alignment: .leading, spacing: Spacing.sm) {
            TextField("Title (optional)", text: editing.title)
                .textFieldStyle(.plain)
                .padding(Spacing.sm)
                .background(fieldBackground)
            TextEditor(text: editing.body)
                .font(Typography.text)
                .scrollContentBackground(.hidden)
                .frame(height: 100)
                .padding(Spacing.xs)
                .background(fieldBackground)
                .accessibilityLabel("Note")
            Text(sharing(plan) + " Keep secrets out of memory.")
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
                (text.isEmpty || entry.body.localizedCaseInsensitiveContains(text)
                    || entry.title?.localizedCaseInsensitiveContains(text) == true)
        }
        if entries.isEmpty {
            Text(text.isEmpty ? "No notes on this Work or its ancestors." : "No matching notes.").emptyLine()
        }
        LazyVStack(alignment: .leading, spacing: Spacing.md) {
            ForEach(entries) { entry in
                let owner = value.ownerName(entry.owner)
                VStack(alignment: .leading, spacing: Spacing.xs) {
                    HStack {
                        Text("\(entry.relation == .local ? "Local" : "Inherited") · \(owner)")
                            .font(Typography.meta)
                            .foregroundStyle(palette.textSecondary)
                        Spacer()
                        Menu("Actions") {
                            Button("Edit") { draft = Draft(entry) }
                            if let destination = entry.promoteTo {
                                Button("Promote to \(value.ownerName(destination))") {
                                    write(.memoryPromote(directory: directory, id: entry.id, destination: destination),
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
                        .accessibilityLabel("Actions for \(entry.title ?? owner + " note")")
                    }
                    if let title = entry.title, !title.isEmpty { Text(title).font(Typography.textStrong).textSelection(.enabled) }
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
            update = .memoryEdit(directory: directory, id: id, title: submitted.title, body: submitted.body)
        } else {
            update = .memoryAdd(directory: directory, target: target,
                                title: submitted.title.isEmpty ? nil : submitted.title, body: submitted.body)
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
