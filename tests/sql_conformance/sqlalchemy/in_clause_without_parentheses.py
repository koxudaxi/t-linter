# expect: embedded-parse-error:error
# runtime: raises
import sqlalchemy as sa

ids = [1, 2]
STATEMENT = sa.tstring(t"SELECT 1 WHERE 1 IN {ids}")
