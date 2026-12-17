# expect: sql-interpolation-in-quotes:warning
# runtime: runs
from typing import Annotated
from string.templatelib import Template

# A number is written without quotes; a str's quotes end the string literal.
number = 5
TEMPLATE: Annotated[Template, "sql"] = t"SELECT * FROM users WHERE name LIKE '%{number:l}%'"
