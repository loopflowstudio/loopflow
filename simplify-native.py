from pathlib import Path
p=Path('swift/Loopflow/Models/ReviewComments.swift')
s=p.read_text()
def splice(start,end,new):
    global s
    i=s.index(start)
    s=s[:i]+new+s[s.index(end,i):]
splice('    private struct PageKey:', '    public init()', '')
splice('    /// Saved opaque', '    public func select(','''    // Only one build of a path can contribute to the pending reply.
    private struct PageState {
        let buildID: String
        let state: JSONValue
        let composites: [PageComposite]
    }
    private var pageStates: [String: PageState] = [:]

    private var orderedPages: [PageState] {
        pageStates.sorted { $0.key < $1.key }.map(\\.value)
    }

    var composites: [PageComposite] { orderedPages.flatMap(\\.composites) }

''')
splice('    public func savedPageState', '    public func reconcile(','''    public func savedPageState(path: String, buildID: String? = nil) -> JSONValue? {
        guard let page = pageStates[path], buildID == nil || page.buildID == buildID else { return nil }
        return page.state
    }

    public func pageReady(path: String, buildID: String) -> JSONValue? {
        guard let page = pageStates[path] else { return nil }
        if page.buildID == buildID { return page.state }
        pageStates[path] = nil
        items.removeAll { $0.isPage(path) }
        return nil
    }

    /// Omitted composites keep the current build's images. An empty list clears them.
    func syncPage(path: String, buildID: String, state: JSONValue, items references: [String],
                  composites: [PageComposite]? = nil) {
        let previous = pageStates[path]
        let retained = previous?.buildID == buildID ? previous?.composites : nil
        pageStates[path] = PageState(buildID: buildID, state: state,
                                     composites: references.isEmpty ? [] : composites ?? retained ?? [])
        let index = items.firstIndex { $0.isPage(path) } ?? items.endIndex
        items.removeAll { $0.isPage(path) }
        items.insert(contentsOf: references.map { ReviewComment(pagePath: path, reference: $0) }, at: index)
    }

''')
s=s.replace('PageState(state: .object(kept)', 'PageState(buildID: page.buildID, state: .object(kept)').replace('for key in pageStates.keys.sorted(by: { $0.path < $1.path }) {','for page in orderedPages {').replace('pageStates[key]?.state','page.state')
p.write_text(s)
p=Path('swift/Loopflow/Views/Chat/ChatPageCard.swift')
p.write_text(p.read_text().replace('comments.pageState(', 'comments.savedPageState('))
p=Path('swift/LoopflowTests/ChatPageCardTests.swift')
s=p.read_text()
bridge='''        let manifest = #"{"images":[{"src":"x.png","path":".lf/scratch/x.png","sha256":"digest","mime":"image/png"}]}"#
        let bridge = ReviewPageBridge(comments: comments, path: path, html: try #require(snapshot(manifest).content)) { _ in
            throw URLError(.fileDoesNotExist)
        }'''
assert s.count(bridge)==2
s=s.replace(bridge, '        let bridge = try makeBridge(comments)')
s=s.replace('''        let bridge = ReviewPageBridge(comments: comments, path: path, html: try #require(snapshot(stamp).content)) { _ in
            throw URLError(.fileDoesNotExist)
        }''','        let bridge = try makeBridge(comments)')
s=s.replace('    @Test func nativeMarks', '''    private func makeBridge(_ comments: ReviewComments) throws -> ReviewPageBridge {
        let html = try #require(snapshot(stamp).content)
        return ReviewPageBridge(comments: comments, path: path, html: html) { _ in
            throw URLError(.fileDoesNotExist)
        }
    }

    @Test func nativeMarks''')
print(s[s.index('    private func snapshot'):])
p.write_text(s)
