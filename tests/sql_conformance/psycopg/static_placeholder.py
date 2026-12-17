# expect: sql-static-placeholder:error
# runtime: raises on the server
from typing import Annotated
from string.templatelib import Template

# psycopg makes parameters only from interpolations; PostgreSQL rejects ':uid'.
TEMPLATE: Annotated[Template, "sql"] = t"SELECT * FROM users WHERE id = :uid"
