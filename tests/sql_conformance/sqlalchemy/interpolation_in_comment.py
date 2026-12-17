# expect: sql-interpolation-in-quotes:error
# runtime: raises
from sqlalchemy import tstring

# sqlite3 rejects the parameter the SQL does not use; drivers that write values into the
# SQL, which other dialects have, run it.
name = "b"
STATEMENT = tstring(t"SELECT 1 -- {name}\n")
