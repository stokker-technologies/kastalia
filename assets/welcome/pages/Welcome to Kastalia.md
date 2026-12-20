description:: A tour of every kind of block in Kastalia. This page ships with the app and is in none of your graphs.

- Welcome! Kastalia is an outliner: every line is a block, and blocks nest. This page shows each kind of block once. It is read-only; type in your own pages to try things, and click a block there to see the markup behind it.
- == Text
	- Press *Enter* for a new block, *Tab* and *Shift+Tab* to indent and outdent. Drag a bullet to move a block, or click it to zoom in.
	- *Strong*, _emphasis_, `raw code`, #strike[struck through], #underline[underlined], #highlight[highlighted] and #text(fill: eastern)[coloured text].
	- Water is H#sub[2]O, and E = mc#super[2]. #link("https://github.com/stokker-technologies/kastalia")[Links have labels], and bare addresses such as https://example.org work too.
	- #quote[Knowledge is a game of links.]
- == Headings and Lists
	- = A First-Level Heading
	- == A Second-Level Heading
	- === A Third-Level Heading
	- + Numbered items count themselves
	- + and keep counting
	- + across siblings.
- == Links, Tags and References
	- Link pages with [[Double Brackets]] and tag blocks with #ideas. Typing [[ or # suggests pages and tags, and a link to a page that does not exist yet creates it.
	- Any block can be referenced from anywhere. This one has an id, so the next blocks can show it.
	  id:: 7e1c0b2a-5d3f-4c6e-9a8b-0c1d2e3f4a01
	- A reference shows another block's text live: ((7e1c0b2a-5d3f-4c6e-9a8b-0c1d2e3f4a01))
	- An embed shows the whole block, editable in place:
	- {{embed ((7e1c0b2a-5d3f-4c6e-9a8b-0c1d2e3f4a01))}}
	- Hover a bullet to see its block's label, and right-click it to copy a reference, written `@label` as Typst references a label. Typing (( searches blocks to reference, and `#embed("Page")` embeds a whole page.
- == Tasks
	- Write TODO at the start of a block to make it a task, and *Ctrl+Enter* to move it along. Go > Tasks (Alt+6) lists every open task.
	- DOING Read this page
	- TODO [#A] Create your first page with Ctrl+K
	- TODO [#B] Import your notes from Logseq or Obsidian with File > Import
	- DONE Install Kastalia
	- CANCELED Keep notes in a dozen apps
	- Tasks can have priorities, a SCHEDULED or DEADLINE date, repeats and a time log; Settings > Tasks adds your own statuses.
- == Math
	- Inline math such as $e^(i pi) + 1 = 0$ sits in the text, and display math gets a block of its own, typeset with Typst:
	- $ hat(f)(xi) = integral_(-oo)^(oo) f(t) e^(-2 pi i xi t) dif t $
- == Code
	- ```rust
	  /// Code blocks are highlighted for many languages.
	  fn greet(name: &str) -> String {
	      format!("Welcome to Kastalia, {name}!")
	  }
	  ```
- == Diagrams and Drawings
	- A D2 diagram is text: click it to edit the source, and expand it to fill the window.
	- ```d2
	  direction: right
	  notes: Your Notes {shape: page}
	  graph: Graph {shape: cylinder}
	  server: Your Server
	  phones: Other Devices
	  notes -> graph: every edit
	  graph -> server: encrypted
	  server -> phones: sync
	  ```
	- A drawing takes pen, highlighter and pictures; expand it for a whiteboard.
	- ```drawing
	  size 640 200
	  highlighter amber 22 590.0,55.0,0.55 588.5,64.3,0.55 584.3,72.6,0.55 577.6,79.3,0.55 569.3,83.5,0.55 560.0,85.0,0.55 550.7,83.5,0.55 542.4,79.3,0.55 535.7,72.6,0.55 531.5,64.3,0.55 530.0,55.0,0.55 531.5,45.7,0.55 535.7,37.4,0.55 542.4,30.7,0.55 550.7,26.5,0.55 560.0,25.0,0.55 569.3,26.5,0.55 577.6,30.7,0.55 584.3,37.4,0.55 588.5,45.7,0.55 590.0,55.0,0.55
	  pen ink 3 20.0,175.0,0.55 31.2,168.1,0.55 42.5,161.2,0.55 53.8,154.4,0.55 65.0,147.5,0.55 76.2,140.6,0.55 87.5,133.8,0.55 98.8,126.9,0.55 110.0,120.0,0.55 116.2,122.5,0.55 122.5,125.0,0.55 128.8,127.5,0.55 135.0,130.0,0.55 141.2,132.5,0.55 147.5,135.0,0.55 153.8,137.5,0.55 160.0,140.0,0.55 177.5,134.4,0.55 195.0,128.8,0.55 212.5,123.1,0.55 230.0,117.5,0.55 247.5,111.9,0.55 265.0,106.2,0.55 282.5,100.6,0.55 300.0,95.0,0.55 310.0,99.4,0.55 320.0,103.8,0.55 330.0,108.1,0.55 340.0,112.5,0.55 350.0,116.9,0.55 360.0,121.2,0.55 370.0,125.6,0.55 380.0,130.0,0.55 390.0,126.9,0.55 400.0,123.8,0.55 410.0,120.6,0.55 420.0,117.5,0.55 430.0,114.4,0.55 440.0,111.2,0.55 450.0,108.1,0.55 460.0,105.0,0.55 480.0,113.8,0.55 500.0,122.5,0.55 520.0,131.2,0.55 540.0,140.0,0.55 560.0,148.8,0.55 580.0,157.5,0.55 600.0,166.2,0.55 620.0,175.0,0.55
	  pen blue 2.2 40.0,188.0,0.55 45.6,189.0,0.55 51.2,189.9,0.55 56.8,190.7,0.55 62.4,191.4,0.55 68.0,191.8,0.55 73.6,192.0,0.55 79.2,191.9,0.55 84.8,191.6,0.55 90.4,191.1,0.55 96.0,190.4,0.55 101.6,189.5,0.55 107.2,188.6,0.55 112.8,187.6,0.55 118.4,186.6,0.55 124.0,185.7,0.55 129.6,185.0,0.55 135.2,184.4,0.55 140.8,184.1,0.55 146.4,184.0,0.55 152.0,184.2,0.55 157.6,184.6,0.55 163.2,185.2,0.55 168.8,186.0,0.55 174.4,186.9,0.55 180.0,187.9,0.55 185.6,188.9,0.55 191.2,189.8,0.55 196.8,190.6,0.55 202.4,191.3,0.55 208.0,191.8,0.55 213.6,192.0,0.55 219.2,192.0,0.55 224.8,191.7,0.55 230.4,191.2,0.55 236.0,190.5,0.55 241.6,189.6,0.55 247.2,188.7,0.55 252.8,187.7,0.55 258.4,186.7,0.55 264.0,185.8,0.55 269.6,185.1,0.55 275.2,184.5,0.55 280.8,184.1,0.55 286.4,184.0,0.55 292.0,184.1,0.55 297.6,184.5,0.55 303.2,185.1,0.55 308.8,185.9,0.55 314.4,186.8,0.55 320.0,187.7,0.55 325.6,188.7,0.55 331.2,189.7,0.55 336.8,190.5,0.55 342.4,191.2,0.55 348.0,191.7,0.55 353.6,192.0,0.55 359.2,192.0,0.55 364.8,191.7,0.55 370.4,191.3,0.55 376.0,190.6,0.55 381.6,189.8,0.55 387.2,188.8,0.55 392.8,187.8,0.55 398.4,186.8,0.55 404.0,185.9,0.55 409.6,185.2,0.55 415.2,184.5,0.55 420.8,184.2,0.55 426.4,184.0,0.55 432.0,184.1,0.55 437.6,184.4,0.55 443.2,185.0,0.55 448.8,185.7,0.55 454.4,186.6,0.55 460.0,187.6,0.55 465.6,188.6,0.55 471.2,189.6,0.55 476.8,190.4,0.55 482.4,191.1,0.55 488.0,191.7,0.55 493.6,191.9,0.55 499.2,192.0,0.55 504.8,191.8,0.55 510.4,191.3,0.55 516.0,190.7,0.55 521.6,189.9,0.55 527.2,189.0,0.55 532.8,188.0,0.55 538.4,187.0,0.55 544.0,186.1,0.55 549.6,185.2,0.55 555.2,184.6,0.55 560.8,184.2,0.55 566.4,184.0,0.55 572.0,184.1,0.55 577.6,184.4,0.55 583.2,184.9,0.55 588.8,185.6,0.55 594.4,186.5,0.55 600.0,187.5,0.55
	  pen green 2.5 300.0,95.0,0.55 300.0,68.0,0.55
	  pen green 2.5 300.0,70.0,0.55 318.0,64.0,0.55 300.0,60.0,0.55
	  ```
- == Queries
	- A query block lists blocks from the whole graph and keeps the list live. This one finds the open tasks above; click a cell to change it.
	- ```query
	  table title, status, priority
	  where status in (todo, doing)
	  sort priority desc
	  ```
- == Pictures, Files and Media
	- Drop or paste pictures and files into a block. Pictures show in place, side by side in a gallery when there are several: ![The Kastalia logo](../assets/kastalia.png)
	- Other files show as cards; click one to open it: ![Station list](../assets/stations.csv)
	- Type /audio or /video for a player, and *Ctrl+Shift+T* inserts the time you are at as a timestamp to play from.
- == Find Your Way
	- *Ctrl+K* (Cmd+K on macOS) searches pages and blocks, and *Ctrl+Shift+P* opens the command palette with every command.
	- Type / in a block for every kind of block on this page, and for templates.
	- Each day has its own journal page: Go > Journals (Alt+1) shows today first.
	- *Alt+Left* and *Alt+Right* go back and forward, and Help > Keyboard Shortcuts (Ctrl+/) lists every shortcut.
	- Your notes live in one file on this computer, and every change can be undone. File > Export writes Markdown or PDF.
