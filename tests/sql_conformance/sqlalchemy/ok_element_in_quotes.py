# expect:
# runtime: runs
from sqlalchemy import literal_column, tstring

STATEMENT = tstring(t"SELECT 1 WHERE 'abc' LIKE '%{literal_column('b')}%'")
