description:: Live queries over the whole graph: open tasks as a table, and journal follow-ups.

- Everything still open, most urgent first. Click a cell to change it.
- ```query
  table title, status, priority, deadline, page
  where status in (todo, doing)
  sort priority desc, title
  ```
- Notes from the journals that mention a station.
- ```query
  list
  from journals
  where contains("station")
  ```
