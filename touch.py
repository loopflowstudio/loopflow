from pathlib import Path
import subprocess
import sys
device = Path('.lf/scratch/notice-device').read_text().strip()
assert device
command = ['uv', 'run', 'python', 'scripts/test_ios.py', '--simulator', device, '-only-testing:LoopflowiOSTests/WorkActionsTests/testLivePlainNotice']
with subprocess.Popen(command, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True) as run, open('.lf/scratch/touch2.log', 'w') as log:
    for line in run.stdout:
        log.write(line); log.flush()
        if 'BEGIN-NOTICE-TOUCH' in line and line.startswith('BEGIN-NOTICE-TOUCH'):
            print(line, flush=True)
            x, y = line.strip().split()[-2:]
            pressed = subprocess.run(['axe', 'touch', '--udid', device, '-x', x, '-y', y, '--down', '--up', '--delay', '9.0'])
            print('axe result', pressed.returncode, flush=True)
        if 'testLivePlainNotice]' in line or 'error:' in line or 'TEST FAILED' in line or 'TEST SUCCEEDED' in line or 'NOTICE-RESULT' in line:
            print(line[:350], flush=True)
    sys.exit(run.wait())
