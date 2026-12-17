# expect:
# runtime: runs
from sqlalchemy import JSON, literal, tstring

data = {"a": 1}
STATEMENT = tstring(t"SELECT {literal(data, JSON)}")
