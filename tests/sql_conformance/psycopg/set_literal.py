# expect:
# runtime: raises
from typing import Annotated
from string.templatelib import Template

TEMPLATE: Annotated[Template, "sql"] = t"SELECT * FROM users WHERE id = ANY({ {1, 2} })"
