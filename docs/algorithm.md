# Algorithm

How driftless finds and applies the sync. Constants live in `crates/driftless-core/src/analyze.rs`
and `decode.rs`; this page explains why they are what they are.

## Timeline model

```
target_time = donor_time / speed + offset(segment)
```

`speed` is the playback factor applied to the donor audio (`1001/1000` = play 0.1 % faster).
`offset` is constant within a segment; segments exist when the two releases differ by small edits
(reel changes, re-cut credits). Times are container times of the audio streams: every decode uses
`aresample=async=1:first_pts=0`, so sample 0 is container time 0 and start delays survive.

## 1. Features

- ffmpeg decodes one audio track to mono 8 kHz f32, high-passed at 100 Hz. The resampler's
  anti-alias filter supplies the upper edge (~3.8 kHz): the band where dialogue-independent music
  and effects (the M&E stem both mixes share) carry most transients.
- Envelope: log energy over 2 ms windows at a 1 ms hop, floor -70 dB. Envelopes, not waveforms,
  because the dub's dialogue differs from the original's; raw waveform correlation collapses in
  dialogue scenes while energy transients of the shared M&E stem still line up.
- Detrending (subtract a centred moving average: 250 ms fine, 500 ms coarse) removes level and mix
  differences, leaving transients.
- Envelopes are cached (`<cache dir>/driftless/env-<hash>.f32`, keyed on path, size, mtime, track and
  envelope version). Decoding a 2 h UHD file over a network mount takes 40-140 s; the cache makes
  re-runs and the verification's target decode free. `--no-cache` disables it.

## 2. Coarse search (speed + rough offset)

No manual pre-alignment. For each speed candidate:

1. Warp the 100 Hz donor envelope onto the target time scale (`y(t) = x(t * speed)`).
2. Cut 24 windows of 60 s spread across the donor; locate each in the **whole** target envelope with
   FFT normalised cross-correlation (Pearson per lag, `xcorr.rs`).
3. Keep matches with r >= 0.15 and peak ratio >= 1.1; find the largest cluster of offsets within
   ±150 ms. Score = summed r of the cluster.

Candidates: the frame-rate ratio `target_fps / donor_fps` first, then the known conversions
(1, 1001/1000, 1000/1001, 25/24, 24/25, 25/23.976, 23.976/25). The best score wins; the fps-derived
candidate only wins ties. A wrong speed smears the 60 s windows and scatters the offsets, so the
right one stands out (Southpaw: 19/24 windows agree vs 2/24; Wild Robot: 21/24 vs 1/24).

## 3. Fine probes

A 15 s window every 10 s along the warped 1 kHz donor envelope, searched within ±2 s of the coarse
line. Sub-sample peak by parabolic interpolation. A probe is *confident* with r >= 0.25, peak ratio
>= 1.15 and the peak not on the search edge. Typical precision on confident probes: under 1 ms.

Probes the near search cannot place are searched again within ±300 s (`wide_margin`) and accepted
only with r >= 0.35 and peak ratio >= 1.5, since a wide search has far more chances to hit noise.
This finds scenes cut from or added to one release, and on Southpaw it found that the end credits
run 6.8 s later in the German release (r ≈ 0.93 at +17.833 s), which the near search had matched
to repetitive credits music one period off.

## 4. Fit

- RANSAC on (target time, residual) of the confident probes, weighted by r, tolerance 30 ms, once
  with slope 0 and once with a free slope.
- The exact candidate speed is kept unless the free slope implies drift beyond 250 ms over the
  runtime **and** explains clearly more probes. Edit steps otherwise tilt the line to a bogus speed.
- Segments: the time-ordered residuals are split into levels: a new level starts when at least
  2 consecutive confident probes agree within 8 ms and sit more than 15 ms from the current level.
  Isolated deviating probes are outliers. The level follows slow creep (median of its last 15 probes).
- Pruning: a level whose stretch is explained better (by 0.05 mean correlation, 4 s windows) by a
  neighbour's offset is merged into that neighbour; equal neighbours then join. This removes levels
  locked onto repetitive music.
- Step placement: between the last probe of one level and the first of the next, a 4 s window slides
  in 0.25 s steps; at each position the correlation under the old and new offset is compared and the
  split maximising "old fits before, new fits after" wins; a second pass with 1 s windows at 20 ms
  refines it (precision about 0.1 s where the M&E stem is audible).
- Steps are **not** snapped to picture cuts: on Southpaw the audio switches 0.65-0.9 s *before* the
  nearest scene cut at most steps (J-cuts: the next shot's sound starts early), so a picture-snapped
  splice would be wrong for most of a second.
- Gaps: a forward jump larger than 0.5 s means the target has content the donor lacks (a scene cut
  from the donor). Its length is the jump; its start maximises clear evidence (r > 0.1) for the old
  offset before and the new one after, ignoring dialogue windows that hover around zero for both.
  When several positions explain the evidence equally, the gap covers the whole range (the dub
  plays only where its offset is proven) and a warning names the spot. Backward jumps (the donor has
  extra content) are plain steps: the extra donor audio is skipped.
- Lead and tail gaps: target time before the donor's first sample and after its last.
- Quiet cut: a step (not a gap) then moves to the quietest 300 ms of the dub (both sides of the
  splice) within ±0.5 s, never past the probes that measured either offset, so a splice lands in a
  pause instead of mid-word. (±3 s, as remuxy uses, moved a Southpaw step 2.8 s, leaving 2.8 s 90 ms
  off.) The dub's envelope is decoded separately when the analysis ran on an anchor track.

## 5. Render + mux

Codec choice (`--codec auto`): when speed is 1, there is a single segment and the offset is not
negative, the donor packets are stream-copied with shifted timestamps (`-itsoffset`), lossless and
fast. Otherwise the dub is re-encoded: FLAC by default, AAC/AC3/E-AC3/Opus on request, at 48 kHz
unless told otherwise.

```
ffmpeg #1: donor track -> async/first_pts=0 -> exact stretch -> f32 PCM ─┐
driftless: per output sample, pick the segment, read donor sample n - offset; 10 ms crossfade at steps
ffmpeg #2: target (-map 0 -map -0:d, -c copy) + PCM -> FLAC -> output.partial.mkv
```

- Exact stretch for `p/q`: `aresample=B, asetrate=B*p/q, aresample=<donor rate>` with `B` a multiple
  of `q` near 48 kHz, so all rates are integers and the ratio is exact. Non-standard factors fall back
  to `atempo`.
- The router places samples on the target timeline and stops at the target's duration.
- Gaps are filled with the target's reference track (a third ffmpeg decodes it onto the dub's
  layout and rate), level-matched by the median dub/original level difference measured on the
  envelopes where both play, with 10 ms crossfades. `--no-fill` leaves them silent.
- All target streams are copied; data streams and embedded cover images are dropped (Matroska cannot
  hold the first, ffmpeg would turn the second into video tracks); `mov_text` subtitles become SRT;
  DVD/Blu-ray PCM becomes FLAC. Chapters and global metadata come from the target.
- The new track gets language (ISO 639-2/B) and title; with `--default` it becomes the default audio
  track (only the default flag of the others is cleared; forced/comment flags stay).
- The partial file is a dotfile, so media servers never pick up an unverified file.

## 6. Verification

The output's new track is decoded like any other track (container time, so a lost delay shows up)
and probed against the target's reference track with speed 1 and offset 0, every 10 s.
Pass requires all of:

- audio track count = target + 1, video stream identical (codec, size, fps), language tag as planned,
  duration within 2 s of the target;
- at least 20 (and 25 % of) probes confident;
- >= 90 % of confident probes within the threshold (default 40 ms) and the median within half of it.

With a nudge the expected offset is the nudge, not 0. `--integrity` adds a packet-hash comparison
of every copied stream (target vs output).

On failure the partial output is deleted (or kept as `*.FAILED.mkv` with `--keep-failed`).
