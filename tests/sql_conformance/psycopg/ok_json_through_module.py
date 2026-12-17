# expect:
# runtime: runs
from typing import Annotated
from string.templatelib import Template
import psycopg

data = {"a": 1}
TEMPLATE: Annotated[Template, "sql"] = t"SELECT * FROM users WHERE data = {psycopg.types.json.Json(data)}"
