# Effects & DSP

All processing is done in 64-bit floating point. The same chain runs on Linux,
macOS and Windows.

## Signal flow

```
applications ─▶ chain ─▶ output device

chain, in this order:
  1. Preamp           gain in dB
  2. Equalizer        parametric bands
  3. Convolution      WAV impulse response (off until you load one)
  4. Fidelity         harmonic exciter
  5. Ambience         reverb
  6. Surround         stereo widener
  7. Dynamic Boost    more level, held by a limiter
  8. Bass             bass boost or cut around 90 Hz
  9. Crossfeed        headphone crossfeed
 10. Dither           TPDF dither (off by default)
```

After the chain, the channel routing is applied (for example a left / right
swap). With power off, the sound passes through unchanged.

## Parametric EQ

- **Band types.** The apps offer eight: peaking, low shelf, high shelf, low
  pass, high pass, band pass, notch and all pass. The filter engine has fourteen
  variants in total; the extra ones are the shelf and pass forms that
  EqualizerAPO files can ask for (`LS 12dB`, `LSC`, `LP`, `LPQ` and so on).
- **As many bands as you add.** There is no fixed number.
- **Slope** per band: 12, 24 or 48 dB per octave, for shelves, low pass and
  high pass.
- **Scope** per band: stereo, mid or side. Mid is what both channels share,
  side is the difference between them.
- **Channels** per band: a band can be limited to some channels.
- **Dynamic EQ** per peaking band: the gain of the band moves while the level
  in its range is above a threshold. It adds no delay.

  | Setting | Range | Default |
  | --- | --- | --- |
  | Threshold | -80 to 0 dBFS | -30 dBFS |
  | Range (how far the gain moves) | -24 to +24 dB | -6 dB |
  | Attack | 0.1 to 500 ms | 5 ms |
  | Release | 1 to 5000 ms | 150 ms |

- **Phase mode.** *Minimum phase* is the default and adds no delay. *Linear
  phase* does not shift the phase, at the cost of delay: 8448 samples at
  48 kHz, which is 176 ms. Only plain stereo bands without dynamic EQ are
  rendered in linear phase; mid, side and dynamic bands stay minimum phase.
  `resonance status` shows the added delay.
- **Audition.** *Solo* plays one band alone and bypasses the others. *Listen*
  plays only the frequency range that band works on. An audition is never
  saved, and linear phase is suspended while it is on.

Slope, scope, dynamic EQ and per-channel EQ are hidden in the apps until you
switch them on; see [Configuration](Configuration#advanced-feature-visibility).

## Convolution / impulse-response loader

Convolution applies a WAV impulse response, for example a room correction or a
headphone virtualizer.

- Load one with `resonance ir <file.wav>`, in the Convolution section of the
  Effects page in the desktop app, or with `I` in the terminal app. The last
  two are hidden until switched on in the settings.
- The impulse response is resampled to the rate the chain runs at.
- At most 10 seconds are used; a longer file is cut.
- A mono file is applied to every channel. A file with several channels is
  applied channel by channel.
- It adds a fixed delay of 256 samples (about 5 ms at 48 kHz).
- The loaded file and its on / bypass state are saved in profiles.

## FxSound-matched effects

Five effects are tuned to match **FxSound**, so that a `.fac` preset sounds the
same here. A `.fac` file stores each knob as a number from 0 to 127; Resonance
uses that number divided by 127 as the amount.

- **Fidelity** adds harmonics to the treble. The signal above about 4.5 kHz
  (a high-pass at 4465 Hz) is driven through a sine shaper and mixed back in:
  `out = x + 1.5·sin(drive·hp)`, with `drive` going from 0 to 3.393.
- **Ambience** is a short reverb (eight comb filters and four all-pass filters
  per channel). The amount is first scaled by 0.34, then sets the decay:
  `0.095·10^(amount·0.34)`, at most about 0.21. More of the reverb is mixed in
  as the amount rises; from about 93 % up the mix is 0.273 wet to 0.897 dry.
  Below about 9 % the effect is bypassed.
- **Surround** widens the stereo image. With `s = amount·0.7`, the side signal
  is multiplied by `1 + 3·s` and the centre by `1 − 0.3·s`. A negative amount
  narrows the image toward mono. It works on stereo streams only.
- **Dynamic Boost** makes the sound louder: up to +12 dB of gain, followed by a
  limiter that looks 0.75 ms ahead and keeps peaks at or below 0.9 of full
  scale.
- **Bass** is a peaking filter at 90 Hz with Q 2.5. The amount goes from
  −15 dB to +15 dB.

## Extra effects

- **Crossfeed** is for headphones. It mixes a low-passed copy (700 Hz) of each
  channel into the other one, at up to half level, and keeps the overall level
  the same. On streams with more than two channels it works on the front left
  and right pair only.
- **Dither** adds TPDF dither for an output of 16, 20 or 24 bits. It is the
  last step and is off by default.

Each effect has an on switch and an amount. Surround and Bass go both ways
(negative and positive); the others go from 0 to 100 %.
