import sqlite3,os
from pathlib import Path
with sqlite3.connect(os.environ['FIXTURE_DB']) as c:
 c.executescript(Path('schema.sql').read_text())
 c.executemany('INSERT INTO stock VALUES(?,?,?,?)',[(1,10,1,7),(2,10,1,11)])
