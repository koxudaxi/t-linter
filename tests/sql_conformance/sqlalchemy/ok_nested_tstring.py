# expect:
# runtime: runs
from sqlalchemy import tstring

STATEMENT = tstring(t"SELECT 1 WHERE {tstring(t'1 = 1')}")
