exec(open('.lf/scratch/edit.py').read())
p='LoopflowTests/OffscreenSnapshotHarnessTests'
before(p,'            case .shellCloseFailure:\n                let window = try #require(fixture.page)\n                let transport = try #require(window.store.transport as? WorkFixtureTransport)\n                let checkout',r'''            case .workNoticeAbandonRetained:
                let window = try #require(fixture.page)
                let transport = try #require(window.store.transport as? WorkFixtureTransport)
                let siblings = window.store.projection.catalog.filter {
                    ["Retain queued drafts", "Pair a second Mac"].contains($0.work.title)
                }.map(\.id)
                try #require(siblings.count == 2)
                await transport.setRetainedAbandon(for: siblings)
                await window.triage(.abandon, works: siblings)
                await window.answer(try #require(window.asking), with: nil)
''')
edit(p,'                 .endWorkAbandon, .endWorkAbandonChildren, .endWorkAbandonBatch, .workNoticeAbandonRetained, .workNoticeRefusal, .workNoticeParentPr,','                 .endWorkAbandon, .endWorkAbandonChildren, .endWorkAbandonBatch,\n                 .workNoticeAbandonRetained, .workNoticeRefusal, .workNoticeParentPr,')
edit(p,'                        case .workNoticeAbandonRetained, .workNoticeRefusal, .workNoticeParentPr, .workNoticeLeafWaiting: try #require(workWindow.notices.event?.text)','                        case .workNoticeAbandonRetained, .workNoticeRefusal, .workNoticeParentPr, .workNoticeLeafWaiting:\n                            try #require(workWindow.notices.event?.text)')
