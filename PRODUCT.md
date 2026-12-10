# Product

<!-- impeccable:product-schema 1 -->

## Platform

Native desktop (not one of web/ios/android/adaptive): an egui/eframe app, Windows first (one portable
`.exe`), also built for Linux. A terminal UI (ratatui) and a CLI share the same core; the TUI is
derived from the GUI's flow.

## Users

Primary: the author, maintaining a personal film and series library (Plex/Jellyfin-style), adding
dubs (mostly German) from other releases to the best video release. Occasional sessions, one film or
a season at a time. Technically fluent: offsets, segments, codecs and tracks are familiar terms.
A public release is being considered, so a first-time user with less background must be able to
follow the flow without reading docs.

## Product Purpose

Take the best video release of a film (the target) and one or more other releases (donors) that
carry a dub or subtitles; add the chosen donor tracks to the target in sync, without re-encoding the
video, and prove the result by re-measuring it. Success: an output the user trusts without checking
it by ear, and, when something is uncertain, a direct way to look and listen at exactly that spot.

## Positioning

driftless measures instead of trusting metadata: exact speed conversions decided by the audio,
piecewise offsets for edit differences, cut scenes placed by the picture, gaps filled with the
original audio, and an automatic verification that deletes outputs that fail. Other tools apply one
offset and leave the checking to the user.

## Operating Context

- Inputs are large local files (1-20 GB, 4K HEVC, MKV/MP4) on local or network drives; analysis takes
  seconds to minutes, a mux minutes (writing 8-16 GB).
- The user inspects every film before muxing: the offset plot, segments, gaps, warnings, and the
  tracks that will end up in the output.
- Uncertain spots (warnings) are checked by watching the target picture with the planned dub, and by
  switching to the original audio.
- ffmpeg/ffprobe (and optionally mkvmerge) are external tools found next to the executable or on PATH.

## Capabilities and Constraints

- Several donors per output; per file the user chooses tracks: target audio/subtitles kept, donor
  audio/subtitles added (subtitles retimed with the same map). Language, title, default flag, codec,
  nudge, gap filling, muxer.
- Batch mode pairs folders (episode or film title, also across naming schemes): `driftless batch`,
  and batch mode (a queue with manual pairing and drift graphs) in the GUI and the TUI.
- Built-in preview player requested: target video with the planned dub, switchable to the original
  audio, from any point of the plot; needs an audio output library (native, no web).
- Everything runs locally; no network, no accounts.
- egui immediate-mode UI: custom drawing is cheap, native widgets are egui's own.

## Evidence on Hand

- Real test media (outside the repo): Southpaw (24 fps target, 23.976 DE donor, seven segments, a
  cut-scene gap, credits shifted +6.8 s in the audio only) and The Wild Robot (same-speed audio
  despite a 24 fps flag). Synthetic donors: subtitles at known times, a 20 s scene cut from picture
  and sound.
- No users, testimonials or benchmarks beyond these measurements; none may be invented.

## Product Principles

1. Show the measurement, not just the verdict: every number the plan uses is inspectable where it
   applies (on the timeline).
2. Uncertainty is named and located, never smoothed over; the UI leads the user to it.
3. Nothing is written that was not verified; nothing the user did not choose is added.
4. The common case stays short (files in, analyze, check, mux) even when everything is inspectable.
5. Same words everywhere: target, donor, segment, gap, nudge, verify; GUI, TUI and CLI agree.
