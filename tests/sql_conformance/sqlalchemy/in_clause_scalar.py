# expect: sql-in-clause:warning
# runtime: runs
from sqlalchemy import tstring

user_id = 1
STATEMENT = tstring(t"SELECT 1 WHERE 1 IN ({user_id})")
