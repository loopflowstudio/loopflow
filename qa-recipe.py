from pathlib import Path
import re,subprocess
blocks=re.findall(r'```bash\n(.*?)\n```',Path('.lf/qa/server.md').read_text(),re.S)
snippet=blocks[0]+"""
trap 'if [[ -n "${SERVER_PID:-}" ]]; then kill -TERM "$SERVER_PID"; wait "$SERVER_PID"; fi; cd /; rm -rf -- "$QA_ROOT"' EXIT
"""+blocks[1]+"""
for i in {1..150}; do
  if "${qa_lf[@]}" server status | jq -e '.ready'; then break; fi
  sleep .1
done
"${qa_lf[@]}" server status | jq -e '.ready'
"${qa_lf[@]}" work ls --json | grep Orchard
"""
subprocess.run(['/bin/bash','-eu','-o','pipefail','-c',snippet],check=True,env={'PATH':'/usr/bin:/bin'})
