# expect: embedded-parse-error:error
# runtime: raises
from sqlalchemy import tstring

# The module binds n to a number, which SQLAlchemy binds as a parameter.
n = 5
STATEMENT = tstring(t"SELECT 1 LIMT {n}")
