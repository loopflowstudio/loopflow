                let host = UIHostingController(rootView: ScrollView { Text("Body") }.overlay { overlay })
                host.safeAreaRegions = []
                host.view.frame = CGRect(origin: .zero, size: phone)
                host.view.layoutIfNeeded()
                let scroll = try XCTUnwrap(host.view.firstView(UIScrollView.self))
                func hitsBody(_ position: CGFloat) -> Bool {
                    let target = host.view.hitTest(CGPoint(x: phone.width / 2, y: position), with: nil)
                    return target?.isDescendant(of: scroll) == true
                }
                XCTAssertTrue(hitsBody(y - 1))
                XCTAssertFalse(hitsBody(y + 1))
                XCTAssertFalse(hitsBody(y + content.height - 1))
                XCTAssertTrue(hitsBody(y + content.height + 1))
                XCTAssertTrue(hitsBody(phone.height / 2))
