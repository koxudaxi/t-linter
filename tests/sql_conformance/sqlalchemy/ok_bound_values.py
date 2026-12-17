# expect:
# runtime: runs
import sqlalchemy
from sqlalchemy import text, tstring

limit = 5
tail = 0


def rebind():
    global tail
    tail = text("AND 1 = 1")


# Known values bind as parameters, a name may hold None, and SQL text in a name may be
# any clause.
def statements(user_id: int, name: str | None):
    extra = text("AND 1 = 1")
    yield tstring(t"SELECT 1 WHERE 1 = {user_id} AND {name} IS NULL {extra} LIMIT {limit}")
    for value in (1, 2):
        yield tstring(t"SELECT {value}")
    yield tstring(t"SELECT 1 WHERE 1 = 1 {tail}")


def run():
    rebind()
    with sqlalchemy.create_engine("sqlite://").connect() as connection:
        for statement in statements(1, None):
            connection.execute(statement)
