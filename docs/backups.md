# Backups

File > Backups > Back Up Graph saves the open graph with all its attached files as one
`.kastalia-backup` file, wherever you choose, such as another disk. Restore From Backup opens one as a
new graph and leaves the others alone. The file is not encrypted, so keep it somewhere private.

Kastalia also backs up the open graph every hour while it changes, and every graph
[before an update](#before-an-update). Those stay in each graph's `backups` folder
(Show Backups Folder) and hold the text but not the attached files, which a restore takes from the graph
while it is still there.

## Before an Update

Kastalia backs up every graph on this device before an update goes in. Most of the work runs in the
background once the update is staged; on restart, on quit or at the next launch, only the graphs that
changed since are copied again. Each backup is `before-update-<UTC time>.db` in the graph's
`backups` folder, and the newest three stay whatever the hourly backups do. An update leaves attached
files alone, so they are not copied; restoring such a backup brings them from the graph.

If a graph cannot be backed up, for example because the disk is full, the update waits. The Software
Update dialog names the graph and offers **Try Again** and **Update Without Backup**. A graph whose
database is not there, as on an unplugged drive, is skipped.

Where Kastalia cannot install the update itself (deb, rpm, MSI and portable copies), nothing runs before
it: use File > Backups > Back Up Graph first. To go back, install the older release and restore the backup
with File > Backups > Restore From Backup, since an older release refuses a graph a newer one upgraded.
