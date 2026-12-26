description:: Solar weather stations on the slopes above Delphi, reporting every ten minutes.
tags:: project
favorite:: true
status:: Active
stations:: 6

- Six solar-powered stations between the Kastalian spring (#text(fill: eastern)[540 m]) and the Lykeri ridge (#text(fill: eastern)[2,457 m]) measure temperature, humidity, pressure and wind. Each reports over LoRa to a gateway at the Delphi museum, which forwards batches to our server.
- == Architecture
	- ```d2
	  direction: right
	  stations: Six Stations {shape: hexagon}
	  gateway: Museum Gateway
	  server: Server {
	    db: Time Series {shape: cylinder}
	  }
	  map: Trail Map {shape: page}
	  stations -> gateway: LoRa
	  gateway -> server.db: HTTPS
	  server.db -> map: every 10 min
	  ```
	- Details of the wire format live in [[Projects/Parnassus Stations/Telemetry]].
- == Goals
	- + Publish a live wind and snow map for the hiking trail by *spring*.
	- + Keep every station alive through the winter on a #highlight[single 20 W panel].
	- + Open the data under a permissive licence for the #link("https://example.org/meteo")[regional meteorology group].
- == Decisions
	- #decision Send readings as fixed 24-byte frames, not JSON, so one LoRa packet carries a full reading at spreading factor 10.
	  id:: 6a2f8c10-7d4e-4b1a-9c3e-0a1b2c3d4e01
	- #decision Stations sleep between readings and wake on the real-time clock; the gateway, not the station, keeps the clock in step.
	  id:: 6a2f8c10-7d4e-4b1a-9c3e-0a1b2c3d4e02
	- #decision Heat the anemometer bearing only below #text(fill: blue)[−4 °C], when the battery is above 60 %.
	  id:: 6a2f8c10-7d4e-4b1a-9c3e-0a1b2c3d4e03
- == Tasks
	- DOING Calibrate the humidity sensors against the reference hygrometer
	  SCHEDULED: <2026-12-17 Thu>
	  :LOGBOOK:
	  CLOCK: [2026-12-16 Wed 14:05:00]--[2026-12-16 Wed 16:40:00] =>  02:35:00
	  CLOCK: [2026-12-17 Thu 08:30:00]
	  :END:
	- TODO [#A] Replace the cracked solar panel at station 4 (Lykeri)
	  DEADLINE: <2026-12-20 Sun>
	- TODO [#B] Check the battery voltage logs every week
	  SCHEDULED: <2026-12-18 Fri .+1w>
	- TODO Write the data licence and README for the open data release
	  SCHEDULED: <2026-12-22 Tue>
	- DONE Flash firmware 0.4 to all six stations
	  :LOGBOOK:
	  CLOCK: [2026-12-14 Mon 09:00:00]--[2026-12-14 Mon 12:15:00] =>  03:15:00
	  :END:
	- DONE Mount the gateway antenna on the museum roof
	  :LOGBOOK:
	  CLOCK: [2026-12-11 Fri 10:00:00]--[2026-12-11 Fri 11:30:00] =>  01:30:00
	  :END:
	- CANCELED Try a cellular modem at the summit station
