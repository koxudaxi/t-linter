# expect: sql-interpolation-in-name:error
# runtime: raises on the server
from typing import Annotated
from string.templatelib import Template

# PostgreSQL reads logs_$1 as one name and cannot tell the unused parameter's type.
day = "20261217"
TEMPLATE: Annotated[Template, "sql"] = t"SELECT * FROM logs_{day}"
