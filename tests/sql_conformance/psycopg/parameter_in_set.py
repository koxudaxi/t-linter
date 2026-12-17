# expect: sql-parameter-not-allowed:error
# runtime: raises on the server
from typing import Annotated
from string.templatelib import Template

# PostgreSQL takes no parameters in SET.
ms = 5000
TEMPLATE: Annotated[Template, "sql"] = t"SET statement_timeout = {ms}"
