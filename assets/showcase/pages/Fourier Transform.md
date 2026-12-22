description:: Why every signal is a sum of waves, in five formulas.
tags:: research, math

- Any reasonable signal $f(t)$ can be written as a sum of waves. The transform tells you how much of each frequency $xi$ is in it, and the inverse puts the signal back together.
- == The Transform and Its Inverse
	- $ hat(f)(xi) = integral_(-oo)^(oo) f(t) e^(-2 pi i xi t) dif t $
	- $ f(t) = integral_(-oo)^(oo) hat(f)(xi) e^(2 pi i xi t) dif xi $
- == Three Facts Worth Remembering
	- + *Parseval*: energy is the same in both domains, $ integral |f(t)|^2 dif t = integral |hat(f)(xi)|^2 dif xi $
	- + *Convolution* becomes multiplication: $hat(f * g) = hat(f) dot hat(g)$, which is why filters are cheap in the frequency domain.
	- + *Uncertainty*: a signal cannot be narrow in both time and frequency, $sigma_t sigma_xi >= 1 / (4 pi)$.
- == The Discrete Version
	- For $N$ samples the station firmware computes
	- $ X_k = sum_(n=0)^(N-1) x_n e^(-2 pi i k n \/ N), quad k = 0, dots, N - 1 $
	- The FFT does this in $O(N log N)$ instead of $O(N^2)$; we use it to find the dominant gust period in [[Projects/Parnassus Stations]] wind data.
- == Euler, Because It Is Beautiful
	- $ e^(i pi) + 1 = 0 $
