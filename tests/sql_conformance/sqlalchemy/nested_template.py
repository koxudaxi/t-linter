# expect: sql-nested-template:error
# runtime: raises
from sqlalchemy import tstring

STATEMENT = tstring(t"SELECT 1 WHERE {t'1 = 1'}")
