# expect: sql-dict-needs-json-wrapper:error
# runtime: raises
from sqlalchemy import tstring

STATEMENT = tstring(t"SELECT { {'a': 1} }")
