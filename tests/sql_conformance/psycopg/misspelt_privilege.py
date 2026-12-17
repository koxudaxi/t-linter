# expect: sql-misspelt-keyword:warning
# runtime: raises on the server
from typing import Annotated
from string.templatelib import Template

# PostgreSQL's grammar takes any name as a privilege; the server rejects `SELEC` as an
# unrecognized privilege type.
role = "app"
TEMPLATE: Annotated[Template, "sql"] = t"GRANT SELEC ON ALL TABLES IN SCHEMA public TO {role:i}"
