# expect: sql-interpolation-in-name:warning
# runtime: runs
from typing import Annotated
from string.templatelib import Template

# A number joins the name; a str's quotes end it.
year = 2026
TEMPLATE: Annotated[Template, "sql"] = t"SELECT * FROM logs_{year:l}"
