// The showcase's PDF, `assets/Rime on Anemometers.pdf`: a made-up field note.
//
//     uv run --with typst==0.14.8 python -c "import typst; typst.compile('assets/showcase/sources/rime-on-anemometers.typ', output='assets/showcase/assets/Rime on Anemometers.pdf', font_paths=['assets/fonts'], root='.')"

#set document(title: "Rime on Anemometers", author: "Mira Okafor", date: datetime(year: 2026, month: 11, day: 30))
#set page(paper: "a5", margin: (x: 1.7cm, y: 1.8cm), numbering: "1")
#set text(font: "Roboto", size: 9.5pt, fill: rgb("#1d1c1a"))
#set par(justify: true, leading: 0.72em, spacing: 1.1em)
#show heading: set text(font: "Roboto Slab", weight: 600)
#show heading.where(level: 1): set block(above: 1.5em, below: 0.8em)
#show math.equation: set text(font: "New Computer Modern Math")

#text(font: "Roboto Slab", size: 19pt, weight: 700)[Rime on Anemometers]
#v(-0.5em)
#text(fill: luma(90))[Mira Okafor · Parnassus Stations, Field Note 7 · November 2026]
#v(0.4em)

A cup anemometer that freezes does not fail loudly. It reports calm air in the middle of a storm, and the map downstream believes it. This note records what one winter on the Lykeri ridge taught us about keeping the cups turning.

= When Rime Forms

Rime needs supercooled droplets and wind. On the ridge both arrive together: cloud sits on the summit, the air is a few degrees below freezing, and every surface that faces the wind grows ice. Between −2 °C and −8 °C the cups stopped within forty minutes of the cloud arriving.

Colder air was kinder: below −10 °C the droplets freeze in flight and bounce off the cups.

= What the Heater Costs

The bearing heater draws 1.8~W. Holding it #box[$Delta T$] above the air costs
$ P = h A Delta T + dot(m) L_f, $
and the second term, melting what lands, dominates in cloud. A panel that yields 20~W for five hours cannot pay for a heater that never sleeps.

#figure(
  {
    let bars = (("Always", 43.2), ("Below 0 °C", 24.5), ("Below −4 °C", 9.6))
    grid(
      columns: (auto, 1fr),
      column-gutter: 8pt,
      row-gutter: 6pt,
      align: (right + horizon, left + horizon),
      ..bars.map(((name, energy)) => (
        text(8.5pt, name),
        stack(dir: ltr, spacing: 5pt, rect(width: energy / 43.2 * 78%, height: 10pt, fill: rgb("#a63d2a").lighten(25%)), align(horizon, text(8.5pt)[#energy Wh])),
      )).flatten()
    )
  },
  caption: [Heater energy per day, by rule.],
)

= Recommendation

Heat the bearing only when the air is below −4 °C and the battery is above 60~%. Flag any station that reports calm while its neighbours report more than #box[8 m/s]. A silent anemometer is a frozen one.
