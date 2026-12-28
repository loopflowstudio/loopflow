from pathlib import Path
import re, json
root=Path("swift")
for dirname in ['Loopflow','LoopflowDesign','LoopflowMac','LoopflowiOS','LoopflowTests/DesignCatalog']:
    for p in (root/dirname).rglob('*.swift'):
        old=s=p.read_text()
        s=re.sub(r'\.background\((?:theme\.)?palette\.(background|surface|desk|stage)\b',r'.ground(\\.\1',s)
        s=s.replace('.background(palette.codeWell, in: ','.codeWell(in: ').replace('.background(palette.codeWell)', '.codeWell(in: shape)')
        s=re.sub(r', on: \\\.(?:stageWell|background|surface|desk)\b','',s)
        s=s.replace(r'.textSelectionTint(on: \.stage)', '.textSelectionTint()')
        if p.name=='Controls.swift':
            a=s.index('    func textSelectionTint(')
            b=s.index('public struct InputField:',a)
            s=s[:a]+r'''    func textSelectionTint() -> some View {
        #if os(iOS)
        modifier(TextSelectionTint())
        #else
        self
        #endif
    }
}

#if os(iOS)
private struct TextSelectionTint: ViewModifier {
    @Environment(\.ground) private var ground
    @Environment(\.palette) private var palette

    func body(content: Content) -> some View {
        content.tint(palette.definition.textSelectionTint(on: ground).color)
    }
}
#endif

'''+s[b:]
            s=s.replace('    let ground: KeyPath<PaletteDefinition, ThemeRGB>\n','').replace("    /// Name the ground behind the field, before the well's translucent fill.\n",'')
            s=s.replace('        self.ground = ground\n','').replace('control.modifier(TextSelectionTint(ground: ground, style: style))','control.textSelectionTint()')
            s=re.sub(r',\n +on ground: KeyPath<PaletteDefinition, ThemeRGB> = \\\.stage','',s)
            s=s.replace(', on: ground','')
        if p.name=='BrandColors.swift':
            s=re.sub('    /// The ground inside a code well.*\n    public var stageWell:.*\n','',s).replace('stageWell','well(on: stage)')
        if p.name=='Pane.swift':
            s=s.replace('        return content\n',r'''        let ground = isFocused ? palette.definition.stage : palette.definition.stageUnfocused
        return content
            .environment(\.ground, ground)
''').replace('shape.fill(isFocused ? palette.stage : palette.stageUnfocused)','shape.fill(ground.color)')
        if p.name=='MobileListHeading.swift':
            s=s[:s.index('    var ground:')]+r'''    @Environment(\.ground) private var ground

'''+s[s.index('    func body(content:'):]
            s=s.replace(', on: ground','').replace('palette.definition[keyPath: ground].color','ground.color')
        if p.name in ['TaskListView.swift','MobileRepositoryPicker.swift']:
            ground=r'.ground(\.stage)' if p.name=='TaskListView.swift' else r'.ground(\.background)'
            s=re.sub(r'^ +'+re.escape(ground)+'\n','',s,flags=re.M)
            s=s.replace(r', ground: \.background','')
            i=s.index('\n',s.index('.modifier(MobileListSearch('))
            s=s[:i]+'\n        '+ground+s[i:]
        if p.name=='LoopflowApp.swift':
            s=s.replace('            .ground(\\.background)\n','').replace('            .preferredColorScheme(theme.colorScheme)','            .ground(\\.background)\n            .preferredColorScheme(theme.colorScheme)')
        if p.name=='ThemeChooser.swift':
            s=s.replace('        .ground(\\.background)\n','        .ground(\\.background)\n        .environment(\\.palette, palette)\n')
        if s!=old:
            for m in list(re.finditer(r'^( +)@Environment\(\\\.(theme|palette)\) private var \2\n',s,re.M)):
                start=s.rfind('\n'+m[1][4:]+'}',0,m.start())
                end=s.find('\n'+m[1][4:]+'}',m.end())
                if not re.search(r'\b'+m[2]+r'\b',s[m.end():end]): print('check unused',p,m[2],s[:m.start()].count('\n')+1)
            p.write_text(s)
p=root/'LoopflowTests/ThemeTests.swift'
p.write_text(p.read_text().replace('warm.stageWell','warm.well(on: warm.stage)'))
p=root/'LoopflowTests/DesignDisciplineTests.swift'
s=p.read_text().replace(r'#".textSelectionTint(on: \.stage)"#','".textSelectionTint()"')
i=s.index('    @Test("InputField owns')
s=s[:i]+r'''    @Test("Surfaces publish the ground behind their content")
    func surfacesPublishTheirGround() throws {
        let targets = ["LoopflowDesign", "Loopflow", "LoopflowMac", "LoopflowMobile", "LoopflowiOS", Self.catalog]
        let violations = try Self.violations(in: targets, [
            (#"\.background\s*\(\s*(?:theme\.)?palette\.(?:stage|background|surface|desk|codeWell)\b"#,
             "use .ground or .codeWell(in:) to publish the background", false),
        ]).filter { !$0.hasPrefix("LoopflowDesign/Tokens/Ground.swift:") }
        #expect(violations.isEmpty, "\(violations.joined(separator: "\n"))")
    }

'''+s[i:]
p.write_text(s)
p=root/'LoopflowTests/Fixtures/design_ratchet_baseline.json'
data=json.loads(p.read_text())
for name,rules in data.items():
    rules['paletteReference']=sum(len(re.findall(r'\bpalette\.[A-Za-z_]',f.read_text())) for f in (root/name).rglob('*.swift') if 'Design' not in f.parts)
p.write_text(json.dumps(data,indent=2)+'\n')
