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
Pass requires all of:

- audio and subtitle track counts as planned, video stream identical (codec, size, fps), every
  added track's language tag as planned, duration within 2 s of the target;
- interleaving: in four 8 s windows (10/35/60/85 % of the runtime) the packets are read with their
  file positions; every packet of an added audio track must be within 2 s of the video packet
  before it in the file (players read sequentially; audio far from its picture makes some TVs stall).
  Measured: 0.34 s (Southpaw) and 0.27 s (The Wild Robot) with ffmpeg;
- per added audio track: at least 20 (and 25 % of) probes confident; >= 90 % of confident probes
  within the threshold (default 40 ms) and the median within half of it.

With a nudge the expected offset is the donor's nudge, not 0. `--integrity` adds a packet-hash
comparison of every kept target stream (target vs output).

On failure the partial output is deleted (or kept as `*.FAILED.mkv` with `--keep-failed`).
