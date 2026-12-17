# expect:
# runtime: runs
from sqlalchemy import tstring

name = "b"
STATEMENT = tstring(t"SELECT 1 WHERE 'abc' LIKE '%' || {name} || '%'")
