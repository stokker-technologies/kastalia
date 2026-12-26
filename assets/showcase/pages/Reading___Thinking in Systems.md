description:: Meadows on stocks, flows and feedback loops.
tags:: book
author:: Donella Meadows
published:: 2008
rating:: 4

- A primer on seeing the world as stocks that change through flows, steered by feedback loops.
- == Stocks and Flows
	- A stock changes only through its flows: $ (dif S) / (dif t) = "inflow"(t) - "outflow"(t) $
	- A station battery is a clean example: the panel is the inflow, the sensors and heater the outflow, and the heater rule is a balancing loop.
	- ```d2
	  direction: right
	  sun: Solar Panel
	  battery: Battery {shape: cylinder}
	  load: Sensors and Heater
	  rule: Heater Rule {shape: diamond}
	  sun -> battery: charge
	  battery -> load: drain
	  battery -> rule: voltage
	  rule -> load: switch
	  ```
- == Leverage Points
	- + Numbers and parameters are the weakest lever, though they get the most attention.
	- + Feedback loops and their delays are stronger.
	- + The goals of the system, and the mindset behind them, are the strongest.
