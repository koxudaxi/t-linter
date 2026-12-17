# expect: embedded-parse-error:error
# runtime: raises
from sqlalchemy import tstring

uid = 1
where = tstring(t"WHER id = {uid}")
STATEMENT = tstring(t"SELECT 1 {where}")
