# expect: sql-conversion-unsupported:warning
# runtime: runs
from sqlalchemy import tstring

name = "users"
STATEMENT = tstring(t"SELECT {name!r}")
