import hashlib
import json
import tarfile
from pathlib import Path

import pytest

from scripts import release_install_smoke


@pytest.mark.parametrize("damage", [None, "bytes", "version", "manifest"])
@pytest.mark.parametrize("architecture", ["aarch64", "x86_64"])
def test_installer_smoke_checks_selected_binary_behind_entry_gate(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, architecture, damage
):
    monkeypatch.setattr(release_install_smoke.platform, "machine", lambda: architecture)
    home = tmp_path / "home"
    entry = home / ".local/bin/lf"
    entry.parent.mkdir(parents=True)
    selected = home / "selected-lf"
    selected.write_text(
        "#!/bin/sh\n"
        'case "$*" in\n'
        "  --version) echo 'lf 1.2.3' ;;\n"
        "  --help) echo 'Usage: lf' ;;\n"
        "  'list --json') echo '[]' ;;\n"
        "  *) exit 2 ;;\n"
        "esac\n"
    )
    selected.chmod(0o755)
    with tarfile.open(tmp_path / f"lf-{architecture}-unknown-linux-gnu.tar.gz", "w:gz") as archive:
        archive.add(selected, arcname="lf")
    entry.write_text(f'#!/bin/sh\nexec "{selected}" "$@"\n')
    entry.chmod(0o755)
    manifest = home / ".lf-machine/install/active.json"
    manifest.parent.mkdir(parents=True)
    manifest.write_text(
        json.dumps(
            {
                "selection": {
                    "artifact_set": {
                        "artifacts": [
                            {
                                "role": {"kind": "cli"},
                                "path": str(selected),
                                "sha256": hashlib.sha256(selected.read_bytes()).hexdigest()
                                if damage != "manifest"
                                else "0" * 64,
                            }
                        ]
                    }
                }
            }
        )
    )
    if damage == "bytes":
        selected.write_text("changed bytes")
    elif damage == "version":
        entry.write_text("#!/bin/sh\necho 'lf 9.9.9'\n")
    if damage:
        with pytest.raises(RuntimeError, match="differs|reported"):
            release_install_smoke.verify_installation(tmp_path, home, "v1.2.3")
    else:
        assert release_install_smoke.verify_installation(tmp_path, home, "v1.2.3") == {
            "lf-linux": "lf 1.2.3"
        }
