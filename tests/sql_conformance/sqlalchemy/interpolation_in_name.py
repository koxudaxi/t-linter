# expect: sql-interpolation-in-name:error
# runtime: raises
from sqlalchemy import tstring

# A name the f-string built; SQLAlchemy binds the value as a parameter.
year = 2026
STATEMENT = tstring(t"SELECT 1 AS total_{year}")
