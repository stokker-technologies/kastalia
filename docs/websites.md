# Publishing a Website

File > Export > Public Pages as Website writes a folder of HTML files with an index, search and links
between pages. Put the folder on any web host, or open `index.html` from disk.

Only public pages are in it, and every graph starts with all pages private. Public on Website in a
page's menu makes one page public. Settings > Graphs > Pages on Websites makes every page of the open
graph public, journals included, and the same menu then keeps single pages private. A page stores its
own choice as the attribute `public`.

Nothing of a private page is written: links to it are plain text with the words typed, references to
its blocks read Private Block, and embeds of it are left out. Exporting to the same folder again removes
pages that are no longer public, but a copy on a web host stays until you replace it there.

A query shows what it found when you exported, without results on private pages. Each page lists the
works it [cites](citations.md) at its end.

`kastalia export <graph> <folder> --format website` does the same [without the app](cli.md#commands).
