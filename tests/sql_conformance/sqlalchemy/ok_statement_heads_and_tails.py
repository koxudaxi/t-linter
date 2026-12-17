# expect:
# runtime: runs
import sqlalchemy
from sqlalchemy import text, tstring

uid = 1
n = 5
from_users = tstring(t"FROM users u WHERE u.active = {1}")
recent = tstring(t"WITH recent AS (SELECT id FROM users WHERE id > {0})")
insert_head = tstring(t"INSERT INTO users (id, name)")
update_head = tstring(t"UPDATE users")
upsert = tstring(t"ON CONFLICT (id) DO UPDATE SET name = excluded.name")
returning = tstring(t"RETURNING id")
nothing = tstring(t"")


def run():
    with sqlalchemy.create_engine("sqlite://").connect() as connection:
        connection.execute(text("CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT, active INTEGER)"))
        connection.execute(tstring(t"SELECT count(*) {from_users}"))
        connection.execute(tstring(t"SELECT u.id {from_users} LIMIT {n}"))
        connection.execute(tstring(t"{recent} SELECT * FROM recent"))
        connection.execute(tstring(t"{nothing} SELECT * FROM users"))
        connection.execute(tstring(t"{insert_head} VALUES ({uid}, {'a'})"))
        connection.execute(tstring(t"{update_head} SET name = {'b'} WHERE id = {uid}"))
        connection.execute(tstring(t"INSERT INTO users (id, name) VALUES ({uid}, {'c'}) {upsert}"))
        connection.execute(tstring(t"INSERT INTO users (id, name) VALUES ({2}, {'d'}) {returning}"))
