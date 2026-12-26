# ***
#
# Kastalia
#
# SPDX-License-Identifier: Apache-2.0
#
# ***

"""Build a small reading list in the graph open in the app, and read it back.

python examples/tour.py [graph name or folder]
"""

import datetime
import sys

import kastalia
from kastalia import Outline

with kastalia.connect(*sys.argv[1:2], principal="agent:tour") as graph:
    print("Connected to", graph.path)
    page = graph.page("Reading List") or graph.create_page(
        "Reading List",
        Outline("Books #reading", "DONE The Iliad", "TODO The Odyssey"),
        "Articles about [[Homer]]",
    )
    page.properties["due"] = datetime.date(2026, 12, 24)

    for block in page.children:
        print("-", block.text)
        for child in block.children:
            print("  -", child.text, f"({child.status})")
    print("Properties:", page.properties)
    print("To read:", [task.text for task in graph.tasks("todo")])
