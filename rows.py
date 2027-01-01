from pathlib import Path
mac=Path('swift/LoopflowMac/Work')
p=mac/'WorkTreeProjection.swift'
s=p.read_text().replace('''        var completion: QueuedCompletion? {
            execution?.value.workId == id ? execution?.value.completion : nil
        }

        var completionHelp: String? {
            guard let completion, let execution else { return nil }
            return "\\(completion.sentence) · \\(workEvidence(execution))"
        }''','''        var ownExecution: Report<WorkExecution>? {
            execution?.value.workId == id ? execution : nil
        }''').replace('    var execution: WorkExecution { value }','''    var execution: WorkExecution { value }

    var completionHelp: String? {
        value.completion.map { "\\($0.sentence) · \\(workEvidence(self))" }
    }''')
p.write_text(s)
p=mac/'WorkSidebarView.swift'
s=p.read_text().replace('entry.completionHelp','entry.ownExecution?.completionHelp').replace('entry.completion','entry.ownExecution?.value.completion')
p.write_text(s)
p=mac/'WorkDetailView.swift'
s=p.read_text().replace('''                        .help(report.flatMap { report in
                            report.value.completion.map { "\\($0.sentence) · \\(workEvidence(report))" }
                        } ?? child.displayHelp)''','''                        .help(report?.completionHelp ?? child.displayHelp)''')
p.write_text(s)
p=mac/'WorkOutlinerTable.swift'
s=p.read_text().replace('execution.value.statusWord, completion?.word','execution.value.statusWord, execution.value.completion?.word').replace('''            let completion = row?.rollup == nil ? row?.completion : nil
            palette.applyDetail(detail, completion: completion, to: label)
            label.toolTip = row?.completionHelp ?? detail''','''            let leaf = row?.rollup == nil ? row?.ownExecution : nil
            palette.applyDetail(detail, completion: leaf?.value.completion, to: label)
            label.toolTip = leaf?.completionHelp ?? detail''')
p.write_text(s)
p=mac.parent/'Design/NativeTextPalette.swift'
s=p.read_text().replace('guard let completion, completion.status == .failed else {','''guard let completion, completion.status == .failed,
              let suffix = detail.range(of: completion.word, options: [.anchored, .backwards]) else {''').replace('''        let length = completion.word.utf16.count
        label.addAttribute(.foregroundColor, value: warning, range: NSRange(location: label.length - length, length: length))''','''        label.addAttribute(.foregroundColor, value: warning, range: NSRange(suffix, in: detail))''')
p.write_text(s)
p=Path('swift/LoopflowTests/WorkPortfolioTests.swift')
s=p.read_text().replace('    @Test func portfolioAndSidebarUseTheReportedStatusWord()', '''    @Test func queuedCompletionSurvivesNoticeExpiryAndStaysOnItsLeaf() async throws {
        let fixture = try PortfolioFixture(largeCatalog: false, queued: true)
        try await withPalette(fixture.snapshot, localMachineId: "desk") { window, _ in
            let tree = window.store.projection
            let parent = WorkId("release")
            window.setScope(parent)
            window.notices.post(Notice("LOO-12 will complete when PR #1979 merges"))
            window.notices.expire(window.notices.posted)
            #expect(window.notices.current == nil)
            let waiting = try #require(window.sidebarEntries.first { $0.title == "Docs" })
            #expect(waiting.ownExecution?.machine == "desk")
            #expect(waiting.ownExecution?.completionHelp == "LOO-12 will complete when PR #1979 merges · Desk")
            #expect(waiting.ownExecution?.value.completion?.fact.tone == nil)
            #expect(waiting.state(in: tree, narrow: true) == "Completes on merge")
            let failed = try #require(window.sidebarEntries.first { $0.title == "CLI" })
            #expect(failed.state(in: tree, narrow: false) == "Completion failed")
            #expect(failed.ownExecution?.value.completion?.fact.tone == .warning)
            #expect(failed.ownExecution?.value.status == .idle)
            #expect(failed.ownExecution?.completionHelp?.contains("PR #1980 was closed without merging") == true)
            let area = try #require(tree.scopeParent(of: parent))
            let collapsed = try #require(tree.sidebarEntries(.init(root: area)).first { $0.id == parent })
            #expect(collapsed.execution?.value.completion != nil)
            #expect(collapsed.ownExecution == nil)
            #expect(collapsed.state(in: tree, narrow: true).isEmpty)
            #expect(collapsed.activity.waiting == 0 && collapsed.activity.stopped == 0)
        }
    }

    @Test func portfolioAndSidebarUseTheReportedStatusWord()''').replace('         foundAt: [String] = [],\n         editWorks:', '         foundAt: [String] = [], queued: Bool = false,\n         editWorks:')
s=s.replace('        add("working", "Stream build logs", to: area)','''        if queued {
            add("release", "Release", to: area)
            add("docs", "Docs", to: "release")
            add("cli", "CLI", to: "release")
            add("guide", "Publish the migration guide", to: "release")
        }
        add("working", "Stream build logs", to: area)''').replace('        desk += [waiting, working, stopped]','''        var travel = [remote, execution("outside", .working)]
        if queued {
            let data = try loadFixtureData("contract_work_executions.json")
            let rows = try #require(JSONSerialization.jsonObject(with: data) as? [Fields])
            for (id, status) in [("docs", "waiting"), ("cli", "failed")] {
                var row = try #require(rows.first { ($0["completion"] as? Fields)?["status"] as? String == status })
                row["work_id"] = id
                desk.append(row)
            }
            var ready = execution("guide", .idle)
            let sentence = "guide is ready to complete; run lf work complete guide"
            ready["completion"] = ["status": "waiting", "word": "Ready to complete", "sentence": sentence]
            ready["sentence"] = sentence
            desk.append(ready)
            travel.append(execution("docs", .idle))
        }
        desk += [waiting, working, stopped]''').replace('try machine("Travel", [], [remote, execution("outside", .working)])','try machine("Travel", [], travel)')
p.write_text(s)
