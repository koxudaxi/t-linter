# expect:
# runtime: runs
from typing import Annotated
from string.templatelib import Template

ids = [1, 2]
TEMPLATE: Annotated[Template, "sql"] = t"SELECT * FROM users WHERE id = ANY({ids})"
