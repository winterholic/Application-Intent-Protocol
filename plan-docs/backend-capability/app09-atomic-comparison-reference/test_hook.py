# Test-only external synchronization after fresh quote, not business/application LOC.
import time,json,os
from pathlib import Path
D=Path(os.environ.get('FIXTURE_BARRIER_DIR','.'))
def maybe_hold(vals):
    if not (D/'race-enable').exists():return
    (D/f"ready-{vals['request']}").write_text(json.dumps(vals))
    start=time.monotonic()
    while not (D/'race-go').exists():
        if time.monotonic()-start>5:raise RuntimeError('fixture barrier timeout')
        time.sleep(.01)
