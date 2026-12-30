import subprocess
from pathlib import Path
p=Path("swift/LoopflowiOS/MachineConnectionView.swift")
s=p.read_text()
original="@State private var error: FailureText?"
frame=Path('.lf/scratch/live/upgrade.json').read_text()
fixture=original+''' = {
        let message = try! ServerMessage(line: Data(#"'''+frame+'''"#.utf8))
        guard case .error(_, let code, let failure, let data, _) = message else { fatalError() }
        return machineConnectionMessage(ServerError(code: code, failure: failure, data: data))
    }()'''
assert s.count(original)==1
try:
    p.write_text(s.replace(original,fixture))
    subprocess.run(["uv","run","python","scripts/test_ios.py","--screenshots","--output",".lf/scratch/screenshots/failed-pairing","-only-testing:LoopflowiOSTests/MachinePairingTests/testChangeAddressKeepsTheSavedConnectionAndOffersQRFirst"],check=True)
finally:
    p.write_text(p.read_text().replace(fixture,original))
