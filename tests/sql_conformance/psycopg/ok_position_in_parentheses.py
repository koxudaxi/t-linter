# expect:
# runtime: runs
from typing import Annotated
from string.templatelib import Template

name = "users"
TEMPLATE: Annotated[Template, "sql"] = t"SELECT position('s' IN ({name}))"
