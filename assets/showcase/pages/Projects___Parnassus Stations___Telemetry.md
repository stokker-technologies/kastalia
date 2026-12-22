description:: The 24-byte reading frame and how the server checks it.
tags:: project

- Every reading is one frame, as decided in ((6a2f8c10-7d4e-4b1a-9c3e-0a1b2c3d4e01)).
- == Frame Layout
	- ```rust
	  /// One reading, as a station sends it: 24 bytes, little-endian.
	  #[derive(Clone, Copy, Debug)]
	  pub struct Reading {
	      pub station: u8,
	      pub sequence: u16,
	      pub temperature: i16, // Hundredths of a degree Celsius.
	      pub humidity: u16,    // Hundredths of a percent.
	      pub pressure: u32,    // Pascals.
	      pub wind: [u16; 2],   // Speed in cm/s and direction in tenths of a degree.
	      pub battery: u16,     // Millivolts.
	  }

	  impl Reading {
	      pub fn dew_point(&self) -> f64 {
	          let (t, rh) = (self.temperature as f64 / 100.0, self.humidity as f64 / 100.0);
	          let gamma = (rh / 100.0).ln() + 17.62 * t / (243.12 + t);
	          243.12 * gamma / (17.62 - gamma)
	      }
	  }
	  ```
- == Dew Point
	- The server derives the dew point with the Magnus formula, with $a = 17.62$ and $b = 243.12 °C$:
	- $ T_d = (b dot gamma(T, "RH")) / (a - gamma(T, "RH")), quad gamma(T, "RH") = ln("RH" / 100) + (a T) / (b + T) $
	- Below the dew point the sensor housing fogs up, so readings within #highlight[0.5 °C] of it are flagged.
- == Checks
	- + The sequence number must grow by one; gaps are counted, not filled.
	- + A pressure outside 50–110 kPa marks the frame as damaged.
	- + The battery voltage drives the heater rule in ((6a2f8c10-7d4e-4b1a-9c3e-0a1b2c3d4e03)).
