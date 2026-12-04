//! Benchmarks of the Twitch ad blocker's hot paths, run with `cargo bench`.
//!
//! * `m3u8::variants`: once per master playlist (every player start).
//! * `m3u8::strip_ad_segments`: every variant playlist during an ad break
//!   (one every ~2 s per stream).
//! * `Engine::classify`: on the UI thread for **every** Twitch video
//!   request, so it must stay well under a microsecond.
//!
//! Criterion runs each one many times and reports the time per call; a
//! later run says whether a change made it faster or slower.

use criterion::{Criterion, criterion_group, criterion_main};
use std::hint::black_box;
use std::sync::Arc;
use streamforge::http::{HttpClient, HttpError, HttpRequest, HttpResponse};
use streamforge::twitch_adblock::Engine;
use streamforge::twitch_adblock::Options;
use streamforge::twitch_adblock::m3u8;

/// A master playlist with Twitch's usual six qualities.
fn master_playlist() -> String {
    let qualities = [
        ("1920x1080", "60.000", "chunked"),
        ("1280x720", "60.000", "720p60"),
        ("1280x720", "30.000", "720p30"),
        ("852x480", "30.000", "480p30"),
        ("640x360", "30.000", "360p30"),
        ("284x160", "30.000", "160p30"),
    ];
    let mut master = String::from(
        "#EXTM3U\n\
         #EXT-X-TWITCH-INFO:NODE=\"video-edge\",SERVER-TIME=\"1792807122.44\"\n",
    );
    for (resolution, fps, name) in qualities {
        master.push_str(&format!(
            "#EXT-X-MEDIA:TYPE=VIDEO,GROUP-ID=\"{name}\",NAME=\"{name}\",AUTOSELECT=YES\n\
             #EXT-X-STREAM-INF:BANDWIDTH=3422999,RESOLUTION={resolution},\
             CODECS=\"avc1.4D401F,mp4a.40.2\",VIDEO=\"{name}\",FRAME-RATE={fps}\n\
             https://use1.playlist.ttvnw.net/v1/playlist/streamer-{name}.m3u8\n"
        ));
    }
    master
}

/// A variant playlist in an ad break: tracking tags, 15 ad segments, 15
/// live ones and a prefetch line, like Twitch's.
fn ad_playlist() -> String {
    let mut playlist = String::from(
        "#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:6\n\
         #EXT-X-DATERANGE:ID=\"stitched-ad-1\",CLASS=\"twitch-stitched-ad\",\
         X-TV-TWITCH-AD-URL=\"https://ads.example/track?id=1\",\
         X-TV-TWITCH-AD-CLICK-TRACKING-URL=\"https://ads.example/click?id=1\"\n",
    );
    for i in 0..15 {
        playlist.push_str(&format!(
            "#EXT-X-PROGRAM-DATE-TIME:2026-11-26T20:00:{i:02}.000Z\n\
             #EXTINF:2.000,\nhttps://edge.ttvnw.net/v1/segment/ad-{i}.ts\n"
        ));
    }
    for i in 0..15 {
        playlist.push_str(&format!(
            "#EXT-X-PROGRAM-DATE-TIME:2026-11-26T20:01:{i:02}.000Z\n\
             #EXTINF:2.000,live\nhttps://edge.ttvnw.net/v1/segment/live-{i}.ts\n"
        ));
    }
    playlist.push_str("#EXT-X-TWITCH-PREFETCH:https://edge.ttvnw.net/v1/segment/next.ts\n");
    playlist
}

/// A network that serves [`master_playlist`] to every request.
struct CannedMaster(String);

impl HttpClient for CannedMaster {
    fn send(&self, _request: &HttpRequest<'_>) -> Result<HttpResponse, HttpError> {
        Ok(HttpResponse {
            status: 200,
            body: self.0.as_bytes().to_vec(),
        })
    }
}

fn bench_playlists(c: &mut Criterion) {
    let master = master_playlist();
    let ads = ad_playlist();
    c.bench_function("m3u8::variants (6 qualities)", |b| {
        b.iter(|| m3u8::variants(black_box(&master)));
    });
    c.bench_function("m3u8::strip_ad_segments (31 segments)", |b| {
        b.iter(|| m3u8::strip_ad_segments(black_box(&ads), false));
    });

    // Real playlists from a live stream (src/twitch_adblock/fixtures).
    let captured_master = include_str!("../src/twitch_adblock/fixtures/master.m3u8");
    let captured_live = include_str!("../src/twitch_adblock/fixtures/live.m3u8");
    c.bench_function("m3u8::variants (captured master)", |b| {
        b.iter(|| m3u8::variants(black_box(captured_master)));
    });
    c.bench_function("m3u8::strip_ad_segments (captured, no ads)", |b| {
        b.iter(|| m3u8::strip_ad_segments(black_box(captured_live), false));
    });
}

fn bench_classify(c: &mut Criterion) {
    let engine = Engine::with_http(
        Options::default(),
        Arc::new(CannedMaster(master_playlist())),
    )
    .expect("start engine");
    // Register the stream, so its variant URLs are known.
    engine.handle_master(
        "https://usher.ttvnw.net/api/v2/channel/hls/streamer.m3u8?sig=s",
        None,
    );
    let variant = "https://use1.playlist.ttvnw.net/v1/playlist/streamer-720p60.m3u8";
    let segment = "https://edge.ttvnw.net/v1/segment/live-3.ts";
    let master = "https://usher.ttvnw.net/api/v2/channel/hls/streamer.m3u8?sig=s&token=t";

    c.bench_function("Engine::classify (variant)", |b| {
        b.iter(|| engine.classify(black_box(variant)));
    });
    c.bench_function("Engine::classify (segment)", |b| {
        b.iter(|| engine.classify(black_box(segment)));
    });
    c.bench_function("Engine::classify (master)", |b| {
        b.iter(|| engine.classify(black_box(master)));
    });
}

criterion_group!(benches, bench_playlists, bench_classify);
criterion_main!(benches);
