# expect:
# runtime: runs
from psycopg import sql

# PostgreSQL takes a string as an enum label, where as_string() writes the literal.
label = "happy"
table = "users"


def run():
    sql.as_string(t"ALTER TYPE mood ADD VALUE {label} BEFORE 'ok'")
    sql.as_string(t"CREATE TYPE mood AS ENUM ({label}, 'ok')")
    sql.as_string(t"DROP TABLE {table:i}")
