# expect:
# runtime: runs
from typing import Annotated
from string.templatelib import Template

days = 7
TEMPLATE: Annotated[Template, "sql"] = t"SELECT CURRENT_DATE - {days} * INTERVAL '1 day'"
