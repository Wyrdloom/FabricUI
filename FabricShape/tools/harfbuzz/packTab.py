"""Stands in for HarfBuzz's packTab: instead of packing a table, hands its data over as JSON."""
import json, os
class Lang:
    def __init__(self, name): self.name = name
    def type_name(self, t): return t
languages = {"rust": Lang("rust"), "c": Lang("c")}
class Code:
    def __init__(self, *a, **k): pass
    def addArray(self, *a, **k): return ("values", None)
    def print_code(self, *a, **k): pass
class Solution:
    def genCode(self, *a, **k): pass
    def __getattr__(self, name): return 0
def pack_table(data, default=None, mapping=None, compression=None, **k):
    out = os.environ["PACK_OUT"]
    with open(out, "w") as f:
        json.dump({"default": default, "data": {str(int(u)): v for u, v in data.items()}}, f)
    return Solution()
