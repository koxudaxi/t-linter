# expect:
# runtime: runs
from psycopg import sql

user_id = 1


def run():
    sql.as_string(t"INSERT INTO a VALUES ({user_id}); INSERT INTO b VALUES ({user_id})")
