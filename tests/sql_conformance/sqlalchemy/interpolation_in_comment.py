# expect: sql-interpolation-in-quotes:warning
# runtime: raises
from sqlalchemy import tstring

# sqlite3 rejects the parameter the SQL does not use; drivers that write values into the
# SQL run it.
name = "b"
STATEMENT = tstring(t"SELECT 1 -- {name}\n")
