# Captured Twitch playlists

Real playlists from a live Twitch stream, used by the tests in
`../m3u8.rs`. They were captured on 2026-12-04 as an anonymous viewer
(`PlaybackAccessToken` with `playerType: "site"`, then the V2 usher API).

| File | What it is |
| --- | --- |
| `master.m3u8` | the master playlist: five AVC qualities, 1080p60 to 160p30 |
| `live.m3u8` | the 160p30 variant playlist a few seconds later, no ads, with low-latency prefetch lines |

## What was replaced

Twitch puts details about the viewer and signed tokens into its playlists.
Before saving, these were replaced, keeping the structure intact:

- `USER-IP` with `203.0.113.7` (a documentation address) and `USER-COUNTRY`
  with `XX`;
- `SERVING-ID`, `VIDEO-SESSION-ID`, `BROADCAST-ID` and
  `X-TV-TWITCH-SESSIONID` with fixed placeholders;
- the base64 `C` and `E` session values with `scrubbed`;
- each signed variant playlist path with its quality name
  (`/v1/playlist/720p60.m3u8`), each signed segment path with `s<N>.ts`,
  every `?dna=` token with `x`, and the trigger URL token with `t1`.

Do the same to any playlist added here. Check the result by searching for
runs of 24 or more letters and digits: none should be left.

## Still missing

A playlist captured during an ad break (`stitched` ad segments). 30
anonymous sessions on 7 channels on 2026-12-04 got no ads (the master
playlists said `SUPPRESS="true"`), so `strips_ads` in `../m3u8.rs` still
uses a hand-written one.
