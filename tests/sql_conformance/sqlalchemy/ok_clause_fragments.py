# expect:
# runtime: runs
import sqlalchemy
from sqlalchemy import column, text, tstring

uid = 1
n = 5
descending = True
only_active = True
joins = tstring(t"JOIN users u2 ON u2.id = u.id")
where = tstring(t"WHERE u.id = {uid}")
limit = tstring(t"LIMIT {n}")
active = tstring(t"AND u.active = {1}")
sort_col = column("name")
direction = text("DESC") if descending else text("ASC")


def run():
    with sqlalchemy.create_engine("sqlite://").connect() as connection:
        connection.execute(text("CREATE TABLE users (id INTEGER, name TEXT, active INTEGER)"))
        connection.execute(tstring(t"SELECT u.id FROM users u {joins} {where} {limit}"))
        connection.execute(
            tstring(t"SELECT u.id FROM users u WHERE u.id = {uid} {active if only_active else tstring(t'')}")
        )
        connection.execute(tstring(t"SELECT id FROM users ORDER BY {sort_col} {direction}"))
