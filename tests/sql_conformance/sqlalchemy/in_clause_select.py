# expect:
# runtime: runs
from sqlalchemy import literal_column, select, tstring

# A name the module binds only to a SQLAlchemy element renders as that element.
subquery = select(literal_column("1")).scalar_subquery()
STATEMENT = tstring(t"SELECT 1 WHERE 1 IN {subquery}")
