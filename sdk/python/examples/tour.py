# ***
#
# Kastalia
#
# SPDX-License-Identifier: Apache-2.0
#
# ***

"""Build a small reading list in a graph and read it back.

kastalia-serve /tmp/tour --create &      # or open the graph in the app
python examples/tour.py /tmp/tour
"""

import datetime
import sys

import kastalia
from kastalia import Outline

folder = sys.argv[1] if len(sys.argv) > 1 else "graphs/default"
with kastalia.connect(folder, principal="agent:tour") as graph:
    print("connected to graph", graph.info().id)
    found = graph.page("Reading List")
    page = found.id if found else graph.create_page("Reading List", [Outline("Books #reading", ["The Odyssey"])])
    graph.insert_block(page, "Articles about [[Homer]]")
    graph.set_property(page, "due", datetime.date(2026, 12, 24))

    tree = graph.tree(page)
    for block in tree.blocks:
        print("-", block.content)
        for child in block.children:
            print("  -", child.content)
    print("properties:", kastalia.properties(tree.info.properties))
    print("tagged #reading:", len(graph.tagged("reading")))
