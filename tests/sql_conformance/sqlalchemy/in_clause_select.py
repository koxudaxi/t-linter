# expect: sql-in-clause:warning
# runtime: runs
from sqlalchemy import literal_column, select, tstring

subquery = select(literal_column("1")).scalar_subquery()
STATEMENT = tstring(t"SELECT 1 WHERE 1 IN {subquery}")
