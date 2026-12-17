# expect: sql-conversion-unsupported:error
# runtime: raises
from psycopg import sql

user_id = 1


def run():
    sql.as_string(t"SELECT * FROM users WHERE id = {user_id!r}")
