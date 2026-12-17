# expect:
# runtime: runs
import sqlalchemy
from sqlalchemy import text, tstring

# SQLite's grammar takes what sqlparser lacks: PRAGMA values that are names, keywords or
# negative numbers, CREATE TRIGGER IF NOT EXISTS, fts5 column options, and `interval`
# as a column name.
chat_id = 1


def run():
    with sqlalchemy.create_engine("sqlite://").connect() as connection:
        connection.execute(tstring(t"PRAGMA journal_mode=WAL"))
        connection.execute(tstring(t"PRAGMA foreign_keys = ON"))
        connection.execute(tstring(t"PRAGMA cache_size=-64000"))
        connection.execute(text("CREATE TABLE jobs (id INTEGER, chat_id INTEGER, interval INTEGER)"))
        connection.execute(tstring(t"PRAGMA table_info(jobs)"))
        connection.execute(
            tstring(t"CREATE VIRTUAL TABLE IF NOT EXISTS jobs_fts USING fts5(id UNINDEXED, body)")
        )
        connection.execute(
            tstring(t"CREATE TRIGGER IF NOT EXISTS jobs_ad AFTER DELETE ON jobs BEGIN DELETE FROM jobs_fts WHERE id = old.id; END;")
        )
        connection.execute(tstring(t"SELECT id, interval FROM jobs WHERE chat_id = {chat_id}"))
