# expect:
# runtime: runs
from typing import Annotated
from string.templatelib import Template

greeting = "hello"
TEMPLATE: Annotated[Template, "sql"] = t"CREATE FUNCTION greet() RETURNS text AS $$ SELECT {greeting:l} $$ LANGUAGE sql"
