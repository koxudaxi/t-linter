# expect: embedded-parse-error:error
# runtime: raises on the server
from typing import Annotated
from string.templatelib import Template

# PostgreSQL takes a password only as a string, and psycopg sends the value as a parameter.
name = "app"
pw = "secret"
TEMPLATE: Annotated[Template, "sql"] = t"CREATE USER {name:i} WITH PASSWORD {pw}"
