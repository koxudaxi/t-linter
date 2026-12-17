# expect:
# runtime: runs
from psycopg import sql

length = 10
note = "user accounts"


def run():
    sql.as_string(t"CREATE TABLE users (name varchar({length}))")
    sql.as_bytes(t"COMMENT ON TABLE users IS {note}")
