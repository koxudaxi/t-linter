# expect:
# runtime: raises
from sqlalchemy import tstring

STATEMENT = tstring(t"SELECT { {1, 2} }")
