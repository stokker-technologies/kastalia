description:: Every inline style Kastalia draws, with its Typst source.
tags:: reference

- Kastalia's markup is Typst's. Click a block to see its source; the text stays where it is.
- == Text
	- *Strong*, _emphasis_, `raw code`, #strike[struck through] and #underline[underlined].
	- #highlight[Highlighted], #highlight(fill: aqua)[in any colour], and #text(fill: eastern)[coloured text].
	- Water is H#sub[2]O and energy is $E = m c^2$, or E = mc#super[2] without math.
	- #link("https://typst.app/docs")[Links have labels], and bare addresses such as https://example.org work too.
	- #quote[Knowledge is a game of links.]
- == Structure
	- = A First-Level Heading
	- == A Second-Level Heading
	- === A Third-Level Heading
	- + Numbered items count themselves
	- + and keep counting
	- + across siblings.
- == Links, Tags and References
	- [[Fourier Transform]] links a page, #idea tags a block, and ((6a2f8c10-7d4e-4b1a-9c3e-0a1b2c3d4e02)) shows another block's text live.
	- An embed shows a whole block, editable in place:
	- {{embed ((6a2f8c10-7d4e-4b1a-9c3e-0a1b2c3d4e01))}}
