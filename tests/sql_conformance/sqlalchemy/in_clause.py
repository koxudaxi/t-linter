# expect: sql-in-clause:warning
# runtime: raises
from sqlalchemy import tstring

ids = [1, 2]
STATEMENT = tstring(t"SELECT 1 WHERE 1 IN ({ids})")
