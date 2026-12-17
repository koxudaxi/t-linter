# expect: sql-parameter-not-allowed:error
# runtime: raises on the server
from typing import Annotated
from string.templatelib import Template

# INTERVAL takes a quoted string, not a parameter.
days = 7
TEMPLATE: Annotated[Template, "sql"] = t"SELECT CURRENT_DATE - INTERVAL {days} DAY"
