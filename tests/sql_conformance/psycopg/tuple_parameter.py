# expect: sql-tuple-parameter:warning
# runtime: runs
from typing import Annotated
from string.templatelib import Template

TEMPLATE: Annotated[Template, "sql"] = t"INSERT INTO places (location) VALUES ({(1, 2)})"
