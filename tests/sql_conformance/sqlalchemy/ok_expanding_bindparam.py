# expect:
# runtime: runs
from sqlalchemy import bindparam, tstring

ids = [1, 2]
STATEMENT = tstring(t"SELECT 1 WHERE 1 IN {bindparam('ids', ids, expanding=True)}")
