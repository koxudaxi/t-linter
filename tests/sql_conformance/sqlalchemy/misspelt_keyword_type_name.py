# expect: sql-misspelt-keyword:warning
# runtime: runs
from sqlalchemy import tstring

# SQLite reads `DATETIME DEFUALT CURRENT_TIMESTAMP` as the column's type name, so the
# table is made without the default.
STATEMENT = tstring(t"CREATE TABLE logs (created_at DATETIME DEFUALT CURRENT_TIMESTAMP)")
