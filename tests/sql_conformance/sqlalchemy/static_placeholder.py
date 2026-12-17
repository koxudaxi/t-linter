# expect: sql-static-placeholder:error
# runtime: raises
from sqlalchemy import tstring

# A placeholder left from text(); SQLAlchemy binds only interpolations.
STATEMENT = tstring(t"SELECT 1 WHERE 1 = :uid")
