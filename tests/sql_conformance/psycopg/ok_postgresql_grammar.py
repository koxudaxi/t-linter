# expect:
# runtime: runs
from psycopg import sql

# PostgreSQL's grammar takes administration statements that sqlparser lacks.
name = "app"
owner = "app_owner"
pw = "secret"


def run():
    sql.as_string(t"CREATE DATABASE {name:i} OWNER {owner:i} TEMPLATE template0")
    sql.as_string(t"DROP DATABASE IF EXISTS {name:i} WITH (FORCE)")
    sql.as_string(t"CREATE USER {name:i} WITH PASSWORD {pw}")
    sql.as_string(t"DROP OWNED BY {owner:i}")
    sql.as_string(t"ALTER ROLE {name:i} SET search_path = {owner:i}, public")
    sql.as_string(t"COMMENT ON FUNCTION normalize_phone(text) IS {pw}")
    sql.as_string(t"REINDEX INDEX {name:i}")
