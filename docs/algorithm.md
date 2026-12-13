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
- The downmix keeps every channel, the centre included. Measured 2026-12-10 against a centre-free
  downmix (FL+FR of the 5.1/7.1 target) and additionally the stereo dub as L−R: without the centre
  the confident probes fell from 404 to 386 of 744 (Southpaw) and from 390 to 334 of 609 (The Wild
  Robot; median correlation 0.69 → 0.47), with the same segments and offsets; L−R left 58 and 116.
  The centre carries far more shared effects and foley than differing dialogue, and a stereo dub
  folds its own centre into L and R anyway.
- **Side envelope** (second feature, fallback only): tracks with two or more channels also yield
  `c0 − c1` (left minus right) from the same decode pass, as log energy over 20 ms. It cancels what
  is panned to the centre (mostly dialogue) and keeps the stereo music and effects. It helps where
  the two mixes differ: LOTR Fellowship (Extended), 2160p BD 7.1 (new remix) against a German web
  stream (AAC 2.0, older mix), gave 229 confident of 1369 probes on the mix alone (median r 0.12,
  most of them in the end credits) and 432 with the side fallback; at a deliberately wrong offset
  it found nothing. On Southpaw and The Wild Robot the side never places a probe (their side
  matches stay below r 0.4, and most of the weaker ones were wrong), so their results are
  unchanged. A side more than 30 dB below the mix (dual mono) is dropped.
- Envelope: log energy over 2 ms windows at a 1 ms hop, floor -70 dB. Envelopes, not waveforms,
  because the dub's dialogue differs from the original's; raw waveform correlation collapses in
  dialogue scenes while energy transients of the shared M&E stem still line up.
- Detrending (subtract a centred moving average: 250 ms fine, 500 ms coarse) removes level and mix
  differences, leaving transients.
- Envelopes are cached (`<cache dir>/driftless/cache/env-<hash>.f32`, the side as
  `side-<hash>.f32`, empty when the track has no usable side; keyed on path, size, mtime, track,
  trimmed priming and envelope version). Decoding a 2 h UHD file over a network mount takes
  40-140 s; the cache makes re-runs, re-segmenting, the timeline levels and the verification's
  target decode free. A hit sets the files' mtime, so the mtime is the last use; the cache drops
  entries unused for 7 days and keeps under 2 GB, least recently used first (`cache.rs`; when it
  runs: `docs/cli.md`). `--no-cache` disables it.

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
A window the mix cannot place is measured again on the side envelope (when both tracks have one),
confident there only with r >= 0.4 and peak ratio >= 1.3; `probes[].feature` says which (`mix`,
`side`). The precision is the same (LOTR end credits: median deviation 0.4 ms either way).

Probes the near search cannot place are searched again within ±300 s (`wide_margin`) and accepted
only with r >= 0.35 and peak ratio >= 1.5, since a wide search has far more chances to hit noise.
The wide search runs on the mix only.
This finds scenes cut from or added to one release, and on Southpaw it found that the end credits
run 6.8 s later in the German release (r ≈ 0.93 at +17.833 s), which the near search had matched
to repetitive credits music one period off.

## 4. Fit

- RANSAC on (target time, residual) of the confident probes, weighted by r, tolerance 30 ms, once
  with slope 0 and once with a free slope.
- The exact candidate speed is kept unless the free slope implies drift beyond 250 ms over the
  runtime **and** explains clearly more probes. Edit steps otherwise tilt the line to a bogus speed.
- **Segments** (`fit::partition`, change-point detection as in alass's split penalty):
  1. *Support*: a confident probe counts only when at least 2 others within ±60 s agree within
     15 ms (plus the largest drift over their distance). Strays minutes apart drop out (LOTR made
     15 two-probe levels with the old level rule, one of them -201 ms over 7 minutes).
  2. *Weights*: each probe by its evidence, `((r - 0.15) / 0.35)^2` clamped to 0.01...1.
  3. *Optimal partition*: segments, each a line `offset + drift * (t - start)`, minimising
     `sum w * (residual / scale)^2 + penalty * segments (+ penalty per drifting segment)`, solved
     exactly by dynamic programming over segment ends with O(1) weighted least squares from prefix
     sums (1400 probes: under 1 ms). `scale` is the probes' robust noise (median neighbour
     difference), at least 4 ms: differences of a few ms do not matter for sync and the probe noise
     (often 0.5 ms) would make every wobble a segment. `penalty = 10 * 10^((0.5 - sensitivity) * 2)
     * ln n`: sensitivity 0.5 is the default, the slider spans a hundredfold, 0 means one segment.
  4. *Constraints*: at least `--min-segment-probes` (3) probes and `--min-segment-length` (30 s).
     A drift needs 300 s, may reach 500 ppm, and must move the offset at least 15 ms over its segment
     (Southpaw's first segment fits -3 ppm, 10 ms over 49 minutes: flat). Drift modes: auto (a slope
     where it pays for its penalty), off, on.
  A drift also needs at least 12 probes, at least 2 in each third of its segment: two clusters on
  both sides of a step (nothing measured in between) fit any line. The Two Towers' credits made a
  +350 ppm drift from four probes around a +180 ms step before this rule.
  5. *Merging*: neighbouring segments whose lines stay within 12 ms of each other over both are
     merged and refitted (a smaller step only adds a splice; Southpaw's smallest real step is 24 ms).
     Two drifts meeting at a turning point are not merged.
  6. *Pruning*: a segment whose own (mean) offset explains its stretch worse, by 0.05 mean
     correlation in 4 s windows, than a neighbour's offset loses its probes and the partition runs
     again. This removes levels locked onto repetitive music (Southpaw's credits, +379 ms).
- A segment's slope comes from least squares, its offset from the weighted median of its probes
  about that slope: a mean is pulled by the probes next to a step by a few ms, and the step is then
  placed by the 1 ms envelope with that offset (the synthetic insert moved 0.75 s).
- Sensitivity 0 is the robust single offset of the line fit (no drift), as `--linear` was.
- Measured (Dec 2026, defaults): Southpaw gives its 7 known segments, offsets within 1.5 ms of the
  table in `docs/testing.md`, median 0.39 ms, p95 5.1 ms; The Wild Robot 1; LOTR Fellowship 20
  (38 with the old rule), two of them drifting (-82, -45 ppm); The Two Towers 10.
- Boundaries: every confident probe, also those the support filter left out, narrows the search:
  after the last that agrees with the line before, before the first that agrees with the line
  after, widened by half a probe window (a probe is a window centre). The Two Towers' credits
  step moved from 13086 s to 13433 s, between its last old (13347 s) and first new probe (13487 s).
- `resegment` makes the segments again from an analysis' probes (envelopes from the cache) with
  other segment settings: the GUI and TUI redraw a moment after the slider moves.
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
- Gaps by picture: when both files have video, a cut gap placed with more than 0.05 s uncertainty is
  searched again with the pictures (`video.rs`). Both files are decoded around the gap at their
  frame rates as 128x72 grey frames; rows and columns dark in every frame (letterbox) are cropped,
  the rest averaged to 32x18 and normalised per frame, so resolution, crop and grading differences
  drop out. The donor is continuous across a cut scene, so for every candidate start `s` the target
  before `s` is compared with the donor under the old offset and after `s + length` under the new
  one; prefix sums make each candidate O(1). The picture lag between the releases (container delays,
  a frame or two) is measured first on the frames outside the gap. The placement is accepted when
  the 2 s on *both* sides match (mean cosine distance < 0.3) and the minimum is distinct; the gap
  then sits on the target's picture cut, which is also the cut in target time (an editor cuts picture
  and sound together). Southpaw's credits move 6.8 s in the audio only: the picture keeps matching
  the old offset after the "gap", so the check reports no cut and the audio placement stays.
- Lead and tail gaps: target time before the donor's first sample and after its last.
- Quiet cut: a step (not a gap) then moves to the quietest 300 ms of the dub (both sides of the
  splice) within ±0.5 s, never past the probes that measured either offset, so a splice lands in a
  pause instead of mid-word. (±3 s, as remuxy uses, moved a Southpaw step 2.8 s, leaving 2.8 s 90 ms
  off.) The dub's envelope is decoded separately when the analysis ran on an anchor track.

## 5. Render + mux

Every donor has its own map (speed, segments, gaps); any number of donors and of their audio and
subtitle tracks go into one output, next to the kept target tracks. Each added track is rendered to
a hidden sidecar on the target timeline first, then one mux copies everything together.

Codec choice (`--codec auto`, per added audio track): when speed is 1, there is a single segment,
the offset is not negative and nothing is filled, the donor packets are stream-copied with shifted
timestamps (`-itsoffset`), lossless and fast. Otherwise the track is re-encoded: FLAC by default,
AAC/AC3/E-AC3/Opus on request, at 48 kHz unless told otherwise.

```
audio:     ffmpeg (donor track -> async/first_pts=0 -> exact stretch -> f32 PCM)
             -> driftless router (segment per sample, donor sample n - offset, 10 ms crossfades,
                gap fill from a third ffmpeg) -> ffmpeg (encode) -> .<out>.partial.d0a0.mka
copy:      ffmpeg -itsoffset <offset> -i donor -map 0:a:N -c copy -t <target duration> -> .mka
subtitles: ffmpeg -copyts -i donor -map 0:s:N -bsf:s setts=<piecewise map> -> .<out>.partial.d1s0.mks
mux:       ffmpeg -copyts (or mkvmerge): target video, kept audio, added audio, kept subtitles,
           added subtitles, attachments, chapters -> .<out>.partial.mkv
```

- Exact stretch for `p/q`: `aresample=B, asetrate=B*p/q, aresample=<donor rate>` with `B` a multiple
  of `q` near 48 kHz, so all rates are integers and the ratio is exact. Non-standard factors fall back
  to `atempo`.
- The router places samples on the target timeline and stops at the target's duration. It also
  renders any window of the timeline from a seeked source (`mux::Window`), which previews use.
- A drifting segment reads the stretched donor at fractional positions `n - offset(n)` through a
  16-tap Kaiser-windowed sinc (1024 phases, flat to about 21 kHz at 48 kHz); constant segments keep
  whole-frame copies. Subtitles get the same line per run (`TS * scale + offset`).
- **Encoder priming**: lossy encoders put priming in front of the sound (AAC 1024 samples,
  AC3/E-AC3 256, Opus 312) and signal it in Matroska (first block before 0, `initial_padding`).
  The router writes from target frame 0 and leaves the priming to the player. Measured Dec 2026 with
  a click at a known sample: ffmpeg 9.1 drops signalled priming (sound on time); ffmpeg 8.0 keeps
  it (AAC 21.3 ms late, AC3/E-AC3 5.3 ms, Opus 7.2 ms); MP4 edit lists are honoured by both; a
  file whose priming is not signalled (mkvmerge from MP4, ffmpeg copy from MP4) plays late with
  both, so that is the file itself. Every decode driftless runs starts with `decode::lead_filter`,
  which trims the priming when the installed ffmpeg keeps it (`Tools::keeps_matroska_priming`
  encodes and decodes a click once per process; `AudioStream::priming`), so analysis, rendering and
  verification hear a file as a player that honours the signal does, with any ffmpeg version. Until
  Dec 2026 the router started that many frames early instead, which was right only for ffmpeg 8
  and older: with ffmpeg 9 an AAC dub came out 21.3 ms late and failed verification.
- Gaps are filled with the target's reference track (a third ffmpeg decodes it onto the dub's
  layout and rate), level-matched per gap: the median dub/original level difference of the probes
  within 2 minutes of the gap (the film-wide median when fewer than three are confident), with 40 ms
  fades in and out. `--no-fill` leaves them silent.
- Subtitles use the donor's map inverted to donor time: runs `(donor start, offset)` with
  `target = donor / speed + offset`, written as one nested `setts` expression
  (`if(gte(TS*TB,d),TS/s+o/TB,...)`, commas escaped as `\,`). Text and image subtitles alike;
  events mapped before 0 are clamped; `mov_text` becomes SRT. Measured on Southpaw: five events
  across all seven segments land within 0.3 ms of the map.
- The final ffmpeg mux runs with `-copyts`: the sidecars already carry target-timeline timestamps,
  and ffmpeg would otherwise shift every input to start at 0 (a copied track with a +11 s offset,
  subtitles starting at their first event). mkvmerge keeps timestamps by itself.
- Muxer: mkvmerge when installed and the target is Matroska (`--muxer auto`), else ffmpeg. Track ids
  for mkvmerge come from `mkvmerge -J`; its warnings are reported, exit code 2 fails the mux.
- Kept target streams are copied; data streams and embedded cover images are dropped (Matroska
  cannot hold the first, ffmpeg would turn the second into video tracks); `mov_text` subtitles
  become SRT; DVD/Blu-ray PCM becomes FLAC. Chapters, attachments and global metadata come from the
  target.
- Added tracks get language (ISO 639-2/B) and title; the chosen default audio track gets the default
  flag (only the default flag of the others is cleared; forced/comment flags stay).
- The partial file and the sidecars are dotfiles, so media servers never pick up an unverified file;
  sidecars are removed in every case.

## 6. Verification

Every added audio track is decoded like any other track (container time, so a lost delay shows
up) and probed against the target's reference track with speed 1 and offset 0, every 10 s.
It uses both features like the analysis. Pass requires all of:

- audio and subtitle track counts as planned, video stream identical (codec, size, fps), every
  added track's language tag as planned, duration within 2 s of the target;
- interleaving: in four 8 s windows (10/35/60/85 % of the runtime) the packets are read with their
  file positions; every packet of an added audio track must be within 2 s of the video packet
  before it in the file (players read sequentially; audio far from its picture makes some TVs stall).
  Measured: 0.34 s (Southpaw) and 0.27 s (The Wild Robot) with ffmpeg;
- per added audio track: at least 20 probes confident, found in at least 75 % of the film's
  10-minute stretches; >= 90 % of confident probes within the threshold (default 40 ms) and the
  median within half of it. Coverage, not a share of all probes: The Two Towers (different mixes)
  had 210 of 1412 confident (15 %), in all 24 stretches, 95 % of them within 40 ms; 300 probes all
  inside the end credits would not be measurable.

With a nudge the expected offset is the donor's nudge, not 0. `--integrity` adds a packet-hash
comparison of every kept target stream (target vs output).

A track with fewer confident probes than that is *not measurable*: the releases share too little
sound to judge it. When every other check passes and no measured track fails, the verdict is
**unverified** (not fail): the output is kept under its name, with a warning to check it by ear
(exit code 3, batch status `UNVERIFIED`). `verdict` in the JSON is `pass`, `unverified` or `fail`;
`pass` stays true only for `pass`.

On failure the partial output is deleted (or kept as `*.FAILED.mkv` with `--keep-failed`, or the
GUI's and TUI's "keep a failed output" setting).
