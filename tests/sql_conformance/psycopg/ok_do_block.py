# expect:
# runtime: runs
from psycopg import sql

# DO runs an anonymous code block: a string, with an optional LANGUAGE.
code = "BEGIN RAISE NOTICE 'hello'; END"
n = 5


def run():
    sql.as_string(t"DO $$ BEGIN RAISE NOTICE 'hello'; END $$")
    sql.as_string(t"DO LANGUAGE plpgsql {code}")
    sql.as_string(t"DO $$ BEGIN PERFORM {n:l}; END $$ LANGUAGE plpgsql")
