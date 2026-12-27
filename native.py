from pathlib import Path
root=Path('swift/Loopflow')
p=root/'Models/ReviewComments.swift'
s=p.read_text().replace('@MainActor @Observable','''struct PageComposite {
    let name: String
    let data: Data
}

@MainActor @Observable''')
s=s.replace('    private var pageStates: [PageKey: JSONValue] = [:]', '''    private struct PageState {
        let state: JSONValue
        let composites: [PageComposite]
    }
    private var pageStates: [PageKey: PageState] = [:]

    var composites: [PageComposite] {
        pageStates.sorted { $0.key.path < $1.key.path }.flatMap { $0.value.composites }
    }''').replace('path == path }?.value','path == path }?.value.state').replace('buildID: buildID)]\n','buildID: buildID)]?.state\n')
s=s.replace('    public func syncPage(path: String, buildID: String, state: JSONValue, items references: [String]) {','''    func syncPage(path: String, buildID: String, state: JSONValue, items references: [String],
                  composites: [PageComposite]? = nil) {''').replace('        pageStates[PageKey(path: path, buildID: buildID)] = state','''        let key = PageKey(path: path, buildID: buildID)
        let images = composites ?? pageStates[key]?.composites ?? []
        pageStates[key] = PageState(state: state, composites: references.isEmpty ? [] : images)''')
i=s.index('    /// What a page keeps')
j=s.index('    private func pageReceipts',i)
s=s[:i]+'''    /// Keep numbering across rounds, and show already reported operations on remount.
    private static func sentPageState(_ page: PageState) -> PageState? {
        var kept = [String: JSONValue]()
        if case .integer(let next) = page.state["nextMark"], next > 1 {
            kept["nextMark"] = .integer(next)
        }
        if case .array(let receipts) = page.state["receipts"], !receipts.isEmpty {
            kept["receipts"] = .array(receipts.map { entry in
                guard case .object(var receipt) = entry else { return entry }
                receipt["reported"] = .bool(true)
                return .object(receipt)
            })
        }
        return kept.isEmpty ? nil : PageState(state: .object(kept), composites: [])
    }

'''+s[j:]
s=s.replace('guard case .object(let fields) = pageStates[key],\n                  case .array(let receipts) = fields["receipts"]','guard case .array(let receipts) = pageStates[key]?.state["receipts"]')
p.write_text(s)
p=root/'Models/ReviewPageBridge.swift'
s=p.read_text().replace('                comments.syncPage(path: path, buildID: buildID, state: state, items: references)','''                var composites: [PageComposite]?
                if let raw = payload["composites"] {
                    guard let entries = raw as? [[String: String]],
                          let decoded = decodeComposites(entries) else {
                        return ["error": "Cannot attach marked images. Edit the marks and try again."]
                    }
                    composites = decoded
                }
                comments.syncPage(path: path, buildID: buildID, state: state, items: references, composites: composites)''')
s=s.replace('    @concurrent','''    // Reject the whole edit if a picture is invalid. Never pair new numbers with old pixels.
    private func decodeComposites(_ entries: [[String: String]]) -> [PageComposite]? {
        var seen = Set<String>()
        var result = [PageComposite]()
        for entry in entries {
            guard let src = entry["src"], images[src] != nil, seen.insert(src).inserted,
                  let name = entry["name"], let encoded = entry["content_base64"],
                  encoded.utf8.count <= (ChatImagePayload.remoteByteLimit + 2) / 3 * 4,
                  let data = Data(base64Encoded: encoded), data.count <= ChatImagePayload.remoteByteLimit,
                  data.starts(with: [137, 80, 78, 71, 13, 10, 26, 10]) else { return nil }
            result.append(PageComposite(name: name + ".png", data: data))
        }
        return result
    }

    @concurrent''')
p.write_text(s)
chat=root/'Views/Chat'
p=chat/'SessionChatModel.swift'
s=p.read_text().replace('    var isAttachingImage: Bool { !imageImports.isEmpty }','''    private var savingReview = false
    var isAttachingImage: Bool { savingReview || !imageImports.isEmpty }''')
s=s.replace('''                       using steer: @escaping Steer) async {
        guard canSubmit(including: comments) else { return }
        var draft = composerDraft''','''                       attachImage: SessionChatActions.AttachImage? = nil, using steer: @escaping Steer) async {
        guard canSubmit(including: comments) else { return }
        var draft = composerDraft
        if let comments, !comments.composites.isEmpty {
            guard let attachImage else {
                imageError = "Marked images need a Session checkout."
                return
            }
            let original = draft
            let items = comments.items
            savingReview = true
            defer { savingReview = false }
            do {
                for image in comments.composites {
                    let attachment = try await attachImage(.data(image.data, suggestedName: image.name))
                    guard !Task.isCancelled else { return }
                    guard items == comments.items, original == composerDraft, imageImports.isEmpty,
                          acceptsSubmission, isDraftLoaded(), awaitingFirstLive != nil || lastReadSucceeded else {
                        imageError = "Draft or Session changed while saving images. Check the message and send again."
                        return
                    }
                    draft.attachments.append(attachment)
                }
            } catch {
                imageError = error.localizedDescription
                return
            }
        }''')
p.write_text(s)
for f in ['ChatComposerInputMac.swift','ChatComposerInputIOS.swift']:
 p=chat/f
 s=p.read_text().replace('Task { await model.submit(delivery: ', 'Task {\n            await model.submit(delivery: ').replace('including: actions.reviewComments, using: actions.steer) }','including: actions.reviewComments,\n                               attachImage: actions.attachImage, using: actions.steer)\n        }')
 p.write_text(s)
p=chat/'ChatComposerView.swift'
s=p.read_text().replace('''        if !model.composerDraft.attachments.isEmpty {
            attachments
        }''','''        let composites = actions.reviewComments?.composites ?? []
        if !model.composerDraft.attachments.isEmpty || !composites.isEmpty {
            attachments(composites)
        }''').replace('private var attachments: some View','private func attachments(_ composites: [PageComposite]) -> some View')
s=s.replace('''            }
        }
        .scrollIndicators(.hidden)''','''                ForEach(Array(composites.enumerated()), id: \.offset) { _, image in
                    ChatAttachmentChip(
                        attachment: .image(path: image.name, byteCount: image.data.count),
                        canJumpToQuote: model.canJumpToQuote, jumpToQuote: jumpToQuote, remove: nil
                    )
                    .help("Delete the marks on the review page to remove this image.")
                }
            }
        }
        .scrollIndicators(.hidden)''',1)
s=s.replace('    let remove: () -> Void','    let remove: (() -> Void)?').replace('''            Button(action: remove) {
                Image(systemName: "xmark").accessibilityHidden(true)
            }
            .accessibilityLabel("Remove attachment")''','''            if let remove {
                Button(action: remove) {
                    Image(systemName: "xmark").accessibilityHidden(true)
                }
                .accessibilityLabel("Remove attachment")
            }''')
p.write_text(s)
p=Path('swift/LoopflowTests/OffscreenSnapshotHarnessTests.swift')
s=p.read_text().replace('                comments.select(["row"]','''                comments.syncPage(path: path, buildID: page.buildId, state: .object([:]),
                                  items: ["#1 [Iterate] Task row — keep the reason beside the title"],
                                  composites: [PageComposite(name: "task-row-marked.png", data: Data(count: 184_000))])
                comments.select(["row"]''')
p.write_text(s)
