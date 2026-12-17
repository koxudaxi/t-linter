# expect:
# runtime: runs
import sqlalchemy
from sqlalchemy import text, tstring

# SQLite takes a string in single quotes as a name.
uid = 1


def run():
    with sqlalchemy.create_engine("sqlite://").connect() as connection:
        connection.execute(text("CREATE TABLE users (id INTEGER)"))
        connection.execute(tstring(t"INSERT INTO 'users' ('id') VALUES ({uid})"))
        connection.execute(tstring(t"SELECT 'users'.id FROM 'users'"))
        connection.execute(tstring(t"DROP TABLE 'users'"))
