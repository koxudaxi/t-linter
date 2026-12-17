# expect: sql-composable-spec-mismatch:error, embedded-parse-error:error
# runtime: raises
from typing import Annotated
from string.templatelib import Template
from psycopg import sql

TEMPLATE: Annotated[Template, "sql"] = t"SELECT * FROM {sql.Identifier('users')}"
