from pathlib import Path
p=Path('swift/LoopflowiOS/MachineConnectionView.swift')
s=p.read_text().replace("/// The app's root",'''@MainActor
@Observable
final class MachineConnection {
    private(set) var feed: TaskFeed?

    func connect(_ client: RemoteMobileClient) {
        feed?.invalidate()
        feed = TaskFeed(client: client, notices: NoticeCenter())
    }

    func restore() throws {
        if feed == nil, let saved = try MachineKeychain.load() {
            connect(RemoteMobileClient(savedMachine: saved))
        }
    }

    func forget(_ current: TaskFeed) throws {
        guard current === feed else { return }
        try current.forget()
        try MachineKeychain.forget()
        feed = nil
    }
}

/// The app's root''').replace('@State private var client: RemoteMobileClient?', '@State private(set) var connection = MachineConnection()')
a=s.index('            if let client {')
b=s.index('        .alert',a)
s=s[:a]+'''            if let feed = connection.feed {
                MobileDeckView(feed: feed, machineTheme: machineTheme, onForget: {
                    do { try connection.forget(feed) }
                    catch { self.error = "Couldn’t finish deleting this Machine’s saved data. Try Forget Machine again." }
                }, onChangeAddress: { changingAddress = true })
                .id(ObjectIdentifier(feed))
            } else {
                MachineAddressView(replacing: nil) { connection.connect(RemoteMobileClient(savedMachine: $0)) }
            }
        }
        .sheet(isPresented: $changingAddress) {
            if let savedMachine = connection.feed?.client.savedMachine {
                MachineAddressView(replacing: savedMachine) { replacement in
                    connection.connect(RemoteMobileClient(savedMachine: replacement))
                    changingAddress = false
                }
            }
        }
        .task {
            do { try connection.restore() }
            catch { self.error = error.localizedDescription }
        }
        .onChange(of: connection.feed?.client.savedMachine.machineID, initial: true) { _, id in
            machineTheme.show(machineID: id)
        }
'''+s[b:]
s=s[:s.index('\n    private func forget()')]+'}'+s[s.index('\n\nstruct MachineAddressView'):]
p.write_text(s)
p=Path('swift/LoopflowiOS/TaskListView.swift')
s=p.read_text().replace('@ObservationIgnored private let client: RemoteMobileClient','let client: RemoteMobileClient')
a=s.index('                        Button("Forget Machine"')
b=s.index('                    } label:',a)
s=s[:a]+'''                        Button("Forget Machine", role: .destructive, action: onForget)
'''+s[b:]
p.write_text(s)
p=Path('swift/LoopflowiOS/MobileDeckView.swift')
s=p.read_text().replace('    let client: RemoteMobileClient','    let feed: TaskFeed\n    private var client: RemoteMobileClient { feed.client }',1).replace('    @State private var feed: TaskFeed\n','')
s=s[:s.index('    init(client:')]+s[s.index('    private var repository:'):]
p.write_text(s)
for name in ('TaskActionsTests','SessionChatTests','TaskFeedTests'):
 p=Path('swift/LoopflowiOSTests/'+name+'.swift')
 s=p.read_text().replace('MobileDeckView(client: server.client(),','MobileDeckView(feed: TaskFeed(client: server.client(), notices: NoticeCenter()),').replace('MobileDeckView(client: client,','MobileDeckView(feed: TaskFeed(client: client, notices: NoticeCenter()),')
 if name=='TaskFeedTests':
  a=s.index('    func testReplacementRetires')
  b=s.index('    func testStoppedFeed',a)
  t=s[a:b].replace('        let feed = TaskFeed(client: client, notices: NoticeCenter())','''        let root = MachineConnectionView()
        root.connection.connect(client)
        let feed = try root.inspect().find(MobileDeckView.self).actualView().feed''')
  t=t.replace('        feed.invalidate()\n        let reopened = TaskFeed(client: replacement, notices: NoticeCenter())','''        let staleMenu = try root.inspect().find(TaskListView.self).actualView()
        root.connection.connect(replacement)
        let reopened = try root.inspect().find(MobileDeckView.self).actualView().feed
        staleMenu.onForget()
        try root.connection.restore()
        XCTAssertTrue(root.connection.feed === reopened)
        XCTAssertTrue(reopened.client === replacement)''')
  t=t.replace('        XCTAssertThrowsError(try feed.forget())','''        let previous = try MachineKeychain.load()
        defer {
            if let previous { try? MachineKeychain.save(previous) }
            else { try? MachineKeychain.forget() }
        }
        try MachineKeychain.save(client.savedMachine)
        try root.inspect().find(button: "Work").tap()
        try root.inspect().find(button: "Forget Machine").tap()
        XCTAssertTrue(root.connection.feed === feed)
        XCTAssertEqual(try MachineKeychain.load()?.machineID, id)''')
  t=t.replace('        try feed.forget()\n','''        try root.inspect().find(button: "Forget Machine").tap()
        XCTAssertNil(try MachineKeychain.load())
        XCTAssertNil(root.connection.feed)
''')
  s=s[:a]+t+s[b:]
 p.write_text(s)
