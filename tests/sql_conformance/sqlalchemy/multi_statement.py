# expect: sql-multi-statement:error
# runtime: raises
from sqlalchemy import tstring

STATEMENT = tstring(t"SELECT 1; SELECT 2")
