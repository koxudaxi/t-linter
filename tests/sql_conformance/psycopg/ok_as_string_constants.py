# expect:
# runtime: runs
from psycopg import sql

# as_string() writes every value into the SQL.
ms = 5000
days = 7


def run():
    sql.as_string(t"SET statement_timeout = {ms}")
    sql.as_string(t"SELECT CURRENT_DATE - INTERVAL {days} DAY")
