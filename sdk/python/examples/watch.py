# ***
#
# Kastalia
#
# SPDX-License-Identifier: Apache-2.0
#
# ***

"""Print every change to a graph as it happens, whoever makes it: edit in the app and watch.

python examples/watch.py <graph folder>
"""

import sys

import kastalia
from kastalia import proto

folder = sys.argv[1] if len(sys.argv) > 1 else "graphs/default"
with kastalia.connect(folder, principal="agent:watch") as graph:
    for batch in graph.watch():
        for change in batch:
            print(f"{change.seq:>6} {change.actor:<16} {proto.OpKind.Name(change.op):<20} {change.node}")
