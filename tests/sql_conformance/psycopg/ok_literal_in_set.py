# expect:
# runtime: runs
from typing import Annotated
from string.templatelib import Template

# ':l' writes the value into the SQL, where SET takes a constant.
ms = 5000
TEMPLATE: Annotated[Template, "sql"] = t"SET statement_timeout = {ms:l}"
