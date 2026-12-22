# ***
#
# Kastalia
#
# SPDX-License-Identifier: Apache-2.0
#
# ***

"""Print every change to the graph open in the app as it happens: edit there and watch.

python examples/watch.py [graph name or folder]
"""

import sys

import kastalia

with kastalia.connect(*sys.argv[1:2], principal="agent:watch") as graph:
    for change in graph.watch():
        print(f"{change.time:%H:%M:%S} {change.actor:<16} {change.action:<10} {graph.get(change)}")
