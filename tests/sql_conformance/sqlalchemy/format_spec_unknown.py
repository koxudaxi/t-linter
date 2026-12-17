# expect: sql-format-spec-unknown:warning
# runtime: runs
from sqlalchemy import tstring

name = "users"
STATEMENT = tstring(t"SELECT {name:i}")
