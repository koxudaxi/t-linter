# expect: embedded-parse-error:error
# runtime: raises
from sqlalchemy import tstring


# A str binds as a parameter, which cannot name a table.
def select_all(table: str):
    return tstring(t"SELECT * FROM {table}")


STATEMENT = select_all("sqlite_master")
