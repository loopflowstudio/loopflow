from pathlib import Path
root=Path('swift/LoopflowiOSTests')
s=(root/'MachineThemeTests.swift').read_text()
start=s.index('    func testReviewSelection')
end=s.index('    private func checkSelection')
test=s[start:end].replace('testReviewSelectionFollowsThePageAppearance','testCompiledSelectionDemo').replace('machineID: machineID','machineID: "demo"')
test=test[:test.index('        let html =')]+'        let html = ####"""\n'+Path('.lf/scratch/selection.html').read_text()+'\n"""####\n'+test[test.index('        let page ='):]
test=test.replace('selection-page-', 'compiled-page-').replace('let image = try await capture', 'try await capture').replace("range.selectNodeContents(document.querySelector('span'))","range.selectNodeContents(document.querySelector('main p'))").replace('            try checkSelection(image, theme: theme.isDark ? .dark : .light)','')
(root/'SelectionDemo.swift').write_text(s[:s.index('final class MachineThemeTests')]+'final class SelectionDemo: XCTestCase {\n'+test+'}\n')
