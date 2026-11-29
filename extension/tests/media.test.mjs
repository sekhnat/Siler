// Tests for the extension's video feed and site recognisers: `node --test extension/tests/*.test.mjs`.
// The scripts are plain background scripts; they are loaded here into a context of their own.
import { test } from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import vm from "node:vm";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const ext = path.join(here, "..");
const fixture = (p) => fs.readFileSync(path.join(here, "fixtures", p), "utf8");

function load() {
  const ctx = vm.createContext({ URL, URLSearchParams, TextDecoder, console, Date, Math });
  for (const f of ["media/common.js", "media/sites.js", "media/youtube/build.js"]) {
    vm.runInContext(fs.readFileSync(path.join(ext, f), "utf8"), ctx, { filename: f });
  }
  return ctx.Siler;
}
const K = load();
// Objects made in the scripts' context compare by structure only after a JSON round trip.
const plain = (v) => JSON.parse(JSON.stringify(v));

test("responses are told apart: manifests, whole files, and pieces", () => {
  const c = (r) => plain(K.media.classify({ status: 200, ...r }));
  assert.equal(c({ url: "https://cdn.example/v/master.m3u8?token=1" }).kind, "hls");
  assert.equal(c({ url: "https://cdn.example/v/index", mime: "application/vnd.apple.mpegurl; charset=utf-8" }).kind, "hls");
  assert.equal(c({ url: "https://cdn.example/v/manifest.mpd" }).kind, "dash");
  assert.equal(c({ url: "https://cdn.example/x", mime: "application/dash+xml" }).kind, "dash");
  const file = c({ url: "https://cdn.example/movie.mp4", mime: "video/mp4", length: 50_000_000 });
  assert.deepEqual(file, { kind: "file", size: 50_000_000, mime: "video/mp4" });
  // A file read in ranges is listed once, from its first range, with its full size.
  assert.equal(c({ url: "https://cdn.example/movie.mp4", status: 206, mime: "video/mp4", contentRange: "bytes 0-1023/9000000" }).size, 9_000_000);
  assert.equal(c({ url: "https://cdn.example/movie.mp4", status: 206, mime: "video/mp4", contentRange: "bytes 1024-2047/9000000" }), null);
  // Pieces of streams, small files, YouTube's own pieces, and failures aren't videos.
  assert.equal(c({ url: "https://cdn.example/seg-1.ts", mime: "video/mp2t", length: 2_000_000 }), null);
  assert.equal(c({ url: "https://cdn.example/seg-1.m4s", mime: "video/mp4", length: 2_000_000 }), null);
  assert.equal(c({ url: "https://cdn.example/clip.mp4", mime: "video/mp4", length: 100_000 }), null);
  assert.equal(c({ url: "https://rr1---sn-x.googlevideo.com/videoplayback?itag=137", mime: "video/mp4", length: 9_000_000 }), null);
  assert.equal(c({ url: "https://video.fbcdn.net/v/a.mp4?bytestart=0&byteend=999", mime: "video/mp4" }), null);
  assert.equal(c({ url: "https://cdn.example/v/master.m3u8", status: 404 }), null);
  assert.equal(c({ url: "https://cdn.example/page", mime: "text/html" }), null);
});

test("manifests say whether they are a master and how high they go", () => {
  const pick = (o, keys) => Object.fromEntries(keys.map((k) => [k, o[k]]));
  const basic = ["master", "height", "live", "children"];
  const master =
    '#EXTM3U\n#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID="a",NAME="en",URI="audio/en.m3u8"\n#EXT-X-STREAM-INF:BANDWIDTH=1,RESOLUTION=640x360,AUDIO="a"\na.m3u8\n#EXT-X-STREAM-INF:BANDWIDTH=2,RESOLUTION=1920x1080\nb.m3u8\n';
  assert.deepEqual(pick(plain(K.media.inspectManifest("hls", master)), basic), {
    master: true,
    height: 1080,
    live: false,
    children: ["audio/en.m3u8", "a.m3u8", "b.m3u8"],
  });
  const media = "#EXTM3U\n#EXTINF:4,\na.ts\n#EXT-X-ENDLIST\n";
  assert.deepEqual(pick(plain(K.media.inspectManifest("hls", media)), basic), { master: false, height: null, live: false, children: [] });
  assert.equal(K.media.inspectManifest("hls", "<html>"), null);
  const mpd = '<MPD type="static"><Period><AdaptationSet><Representation height="720"/></AdaptationSet></Period></MPD>';
  assert.equal(K.media.inspectManifest("dash", mpd).height, 720);
});

test("manifests say their qualities, length, subtitles and DRM, as the app judges it", () => {
  const hls = (t) => plain(K.media.inspectManifest("hls", "#EXTM3U\n" + t));
  const master = hls(
    '#EXT-X-MEDIA:TYPE=SUBTITLES,GROUP-ID="s",NAME="English",URI="subs/en.m3u8"\n' +
      '#EXT-X-STREAM-INF:BANDWIDTH=800000,RESOLUTION=640x360,CODECS="avc1.4d401e,mp4a.40.2"\nlow.m3u8\n' +
      '#EXT-X-STREAM-INF:BANDWIDTH=5000000,RESOLUTION=1920x1080,CODECS="avc1.640028,mp4a.40.2"\nhigh.m3u8\n',
  );
  assert.deepEqual(master.variants, [
    { height: 360, bandwidth: 800000, codecs: "avc1.4d401e,mp4a.40.2" },
    { height: 1080, bandwidth: 5000000, codecs: "avc1.640028,mp4a.40.2" },
  ]);
  assert.equal(master.subs, true);
  assert.equal(master.audioOnly, false);
  assert.deepEqual(master.drm, []);
  // A media playlist's length is the sum of its pieces, once it has an end.
  assert.equal(hls("#EXTINF:6.0,\na.ts\n#EXTINF:6.0,\nb.ts\n#EXTINF:3.5,\nc.ts\n#EXT-X-ENDLIST\n").duration, 16);
  assert.equal(hls("#EXTINF:6.0,\na.ts\n").duration, null);
  // Audio only: no picture in any variant.
  assert.equal(hls('#EXT-X-STREAM-INF:BANDWIDTH=128000,CODECS="mp4a.40.2"\na.m3u8\n').audioOnly, true);
  // AES-128 is decrypted by the app; SAMPLE-AES with a key format, or FairPlay's skd:, is DRM.
  assert.deepEqual(hls('#EXT-X-KEY:METHOD=AES-128,URI="k.key"\n#EXTINF:6,\na.ts\n').drm, []);
  assert.deepEqual(hls('#EXT-X-KEY:METHOD=SAMPLE-AES,URI="skd://x",KEYFORMAT="com.apple.streamingkeydelivery"\n#EXTINF:6,\na.ts\n').drm, ["FairPlay"]);
  assert.deepEqual(hls('#EXT-X-KEY:METHOD=SAMPLE-AES-CTR,URI="data:x",KEYFORMAT="urn:uuid:edef8ba9-79d6-4ace-a3c8-27dcd51d21ed"\n#EXTINF:6,\na.ts\n').drm, ["Widevine"]);
  const mpd = plain(
    K.media.inspectManifest(
      "dash",
      '<MPD type="static" mediaPresentationDuration="PT1M30.5S"><Period><AdaptationSet mimeType="video/mp4">' +
        '<ContentProtection schemeIdUri="urn:mpeg:dash:mp4protection:2011" value="cenc"/>' +
        '<ContentProtection schemeIdUri="urn:uuid:9a04f079-9840-4286-ab92-e65be0885f95"/>' +
        '<Representation height="1080" bandwidth="4000000" codecs="avc1.640028"/></AdaptationSet>' +
        '<AdaptationSet contentType="text" mimeType="text/vtt"/></Period></MPD>',
    ),
  );
  assert.equal(mpd.duration, 91);
  assert.deepEqual(mpd.drm, ["PlayReady"]);
  assert.equal(mpd.subs, true);
  assert.equal(K.media.estimateSize({ variants: [{ bandwidth: 8_000_000 }], duration: 60 }), 60_000_000);
  assert.equal(K.media.estimateSize({ variants: [], duration: 60 }), null);
});

test("content sniffing tells streams and files from pieces, whatever the address says", () => {
  const bytes = (...parts) => new Uint8Array(parts.flatMap((p) => (typeof p === "string" ? [...p].map((c) => c.charCodeAt(0)) : p)));
  const s = (b, size = null) => K.media.sniff(b, size);
  // The same cases as the app's classify.rs tests.
  assert.equal(s(bytes("#EXTM3U\n#EXT-X-VERSION:3\n")), "hls");
  assert.equal(s(bytes("#EXTM3U\n#EXTINF:1,\na.ts\n")), "hls");
  assert.equal(s(bytes("#EXTM3U\nhttp://x/a.mp3\n")), null); // an M3U without HLS tags
  assert.equal(s(bytes([0xef, 0xbb, 0xbf], '  <?xml?><MPD xmlns="urn:mpeg:dash:schema:mpd:2011">')), "dash");
  assert.equal(s(bytes("<html><body>expired</body></html>")), "html");
  assert.equal(s(bytes("WEBVTT\n\n")), "vtt");
  const ts = new Uint8Array(3 * 188 + 1);
  for (const k of [0, 188, 376]) ts[k] = 0x47;
  assert.equal(s(ts, 2_000_000), "piece");
  assert.equal(s(ts, 300_000_000), "file");
  // An MP4 start is a whole file when big, a stream's first piece when small.
  const ftyp = bytes([0, 0, 0, 24], "ftypisom", [0, 0, 0, 0]);
  assert.equal(s(ftyp, 50_000_000), "file");
  assert.equal(s(ftyp, 1200), "piece");
  assert.equal(s(ftyp), "file"); // size unknown
  assert.equal(s(bytes([0, 0, 0, 24], "moof")), "piece");
  assert.equal(s(bytes([0x1a, 0x45, 0xdf, 0xa3, 0x9f]), 9_000_000), "file");
  assert.equal(s(bytes([0x1f, 0x43, 0xb6, 0x75, 1])), "piece");
  assert.equal(s(bytes("ID3", [3, 0]), 4_000_000), "file");
  assert.equal(s(bytes('{"a":1}')), null);
});

test("the cheap first look lets media, manifests and vague types through, and nothing else", () => {
  const i = (url, mime = "") => K.media.interesting(url, mime);
  assert.equal(i("https://x/api/items?page=2", "application/json"), false);
  assert.equal(i("https://x/app.js", "text/javascript"), false);
  assert.equal(i("https://x/v/index", "application/vnd.apple.mpegurl"), true);
  assert.equal(i("https://x/v/master.m3u8?token=a.b", "text/plain"), true);
  assert.equal(i("https://x/v/seg-1.ts"), true);
  assert.equal(i("https://x/clip", "video/mp4"), true);
  assert.equal(i("https://x/get_playlist.php", "text/plain"), true); // vague: looked at closer
  assert.equal(K.media.rawExt("https://x/a.b/c.M3U8?x=y.mp4#z"), "m3u8");
  assert.equal(K.media.rawExt("https://x/a.b/c"), "");
});

test("JSON is found after a marker in a script", () => {
  const s = 'var x = 1; window.playerConfig = {"a":"}{ \\"q\\"","b":[1,{"c":2}]}; var y;';
  assert.deepEqual(plain(K.media.jsonAfter(s, "window.playerConfig =")), { a: '}{ "q"', b: [1, { c: 2 }] });
  assert.equal(K.media.jsonAfter(s, "nothing ="), null);
});

test("the site and video of a page address", () => {
  const id = (u) => K.sites.idFromUrl(u);
  assert.equal(id("https://www.youtube.com/watch?v=dQw4w9WgXcQ&t=1"), "dQw4w9WgXcQ");
  assert.equal(id("https://youtu.be/dQw4w9WgXcQ"), "dQw4w9WgXcQ");
  assert.equal(id("https://www.youtube.com/shorts/abcdefghijk"), "abcdefghijk");
  assert.equal(id("https://www.youtube-nocookie.com/embed/abcdefghijk?rel=0"), "abcdefghijk");
  assert.equal(id("https://vimeo.com/336812660"), "336812660");
  assert.equal(id("https://player.vimeo.com/video/76979871?h=abc"), "76979871");
  assert.equal(id("https://www.tiktok.com/@scout2015/video/6718335390845095173"), "6718335390845095173");
  assert.equal(id("https://www.instagram.com/reel/Chunk8-jurw/"), "Chunk8-jurw");
  assert.equal(id("https://www.facebook.com/cnn/videos/10155529876156509/"), "10155529876156509");
  assert.equal(id("https://www.facebook.com/watch/?v=10155529876156509"), "10155529876156509");
  assert.equal(K.sites.siteOf("https://m.youtube.com/watch?v=x").id, "youtube");
  assert.equal(K.sites.siteOf("https://example.com/"), null);
});

test("Vimeo: the player config's HLS stream with its subtitle files", () => {
  const [c] = plain(K.sites.vimeoConfig(JSON.parse(fixture("vimeo/config.json")), "https://example.com/blog"));
  assert.equal(c.kind, "hls");
  assert.equal(c.title, "The New Vimeo Player (You Know, For Videos)");
  assert.match(c.url, /^https:\/\/vod-adaptive-ak\.vimeocdn\.com\/.+\/playlist\.m3u8\?/);
  assert.deepEqual(c.ids, ["76979871"]);
  assert.equal(c.referrer, "https://example.com/blog");
  assert.equal(c.hint.subtitles.length, 4);
  assert.deepEqual(c.hint.subtitles.find((s) => s.lang === "en"), {
    url: c.hint.subtitles.find((s) => s.lang === "en").url,
    lang: "en",
    label: "English",
  });
  // The same from the player page's script.
  const html = `<script>window.playerConfig = ${fixture("vimeo/config.json")}; init();</script>`;
  assert.equal(K.sites.fromHtml("vimeo", html, "https://player.vimeo.com/video/76979871").length, 1);
});

test("TikTok: the best H.264 file of the page's item, with the page as referrer", () => {
  const page = "https://www.tiktok.com/@scout2015/video/6718335390845095173";
  const [c] = plain(K.sites.fromHtml("tiktok", fixture("tiktok/video.html"), page));
  assert.equal(c.kind, "file");
  assert.equal(c.key, "tiktok:6718335390845095173");
  assert.match(c.title, /^Scramble up ur name/);
  assert.equal(c.size, 2953029, "the highest H.264 bitrate");
  assert.equal(c.height, 1024);
  assert.equal(c.referrer, page);
  assert.match(c.filename, /\.mp4$/);
  // Item lists (scrolling) carry the same objects.
  const list = { itemList: [JSON.parse(fixture("tiktok/video.html").match(/>(\{.*\})</)[1]).__DEFAULT_SCOPE__["webapp.video-detail"].itemInfo.itemStruct] };
  assert.equal(K.sites.fromBody("https://www.tiktok.com/api/recommend/item_list/?x=1", JSON.stringify(list), page).length, 1);
});

test("Facebook: a DASH manifest beats the plain files; plain files when there is none", () => {
  const page = "https://www.facebook.com/cnn/videos/10155529876156509/";
  const found = plain(K.sites.fromBody("https://www.facebook.com/api/graphql/", fixture("facebook/graphql.ndjson"), page));
  assert.equal(found.length, 2);
  const a = found.find((c) => c.ids.includes("10155529876156509"));
  assert.equal(a.kind, "dash");
  assert.equal(a.title, "A news clip");
  assert.match(a.hint.manifest.body, /^<\?xml version="1.0"\?><MPD /);
  assert.match(a.hint.manifest.body, /hd_video\.mp4\?oe=X&amp;oh=X/);
  assert.equal(a.hint.manifest.base_url, page);
  assert.equal(a.url, page, "the page is the download's link");
  const b = found.find((c) => c.ids.includes("222333444555"));
  assert.equal(b.kind, "file");
  assert.equal(b.url, "https://video.example.fbcdn.net/v/t42/hd2.mp4?oe=X", "HD first");
  assert.equal(b.title, "Only a plain file");
});

test("Instagram: the reel's DASH manifest, else its largest file", () => {
  const page = "https://www.instagram.com/reel/Chunk8-jurw/";
  const found = plain(K.sites.fromBody("https://www.instagram.com/graphql/query", fixture("instagram/web_info.json"), page));
  assert.equal(found.length, 2);
  const a = found.find((c) => c.ids.includes("Chunk8-jurw"));
  assert.equal(a.kind, "dash");
  assert.equal(a.title, "Morning at the lake");
  const b = found.find((c) => c.ids.includes("CDUMkliABpa"));
  assert.equal(b.kind, "file");
  assert.equal(b.url, "https://scontent.example.cdninstagram.com/v/b1080.mp4");
  assert.equal(b.title, "Video by other");
});

test("Instagram feed: the clicked post's video, never just the newest one", () => {
  const page = "https://www.instagram.com/";
  const cands = plain(K.sites.fromBody("https://www.instagram.com/graphql/query", fixture("instagram/feed.json"), page));
  const pick = (ctx) => plain(K.sites.pickVideo(cands, { pageUrl: page, links: [], ...ctx }));
  const ig = (path) => `https://www.instagram.com${path}`;

  // The post's own links say which video it is (its date links to /p/<code>/).
  const clicked = pick({ links: [ig("/clicked_user/"), ig("/p/DfCLICKED02/"), ig("/reels/audio/123/")] });
  assert.ok(clicked?.ids.includes("DfCLICKED02"), `got ${clicked?.key}`);
  assert.equal(clicked.title, "The clicked video");

  // Carousel slides (an ad's) carry no code or user of their own: they take their post's.
  const slide = cands.find((c) => c.ids.includes("4000000000000000901"));
  assert.ok(slide.ids.includes("DfADPOST003"));
  assert.equal(slide.owner, "ad_brand");
  // An ad's post often has no permalink; its poster's profile link finds it, and the
  // video's shape tells its slides apart.
  assert.ok(pick({ links: [ig("/ad_brand/")] })?.ids.includes("4000000000000000901"));
  assert.ok(pick({ links: [ig("/ad_brand/")], width: 540, height: 540 })?.ids.includes("4000000000000000902"));
  assert.ok(pick({ links: [ig("/p/DfADPOST003/")], width: 720, height: 960 })?.ids.includes("4000000000000000901"));

  // Slides of the same shape: the video's length tells them apart.
  const third = { links: [ig("/ad_brand/")], width: 720, height: 960 };
  assert.ok(pick({ ...third, duration: 21.02 })?.ids.includes("4000000000000000903"));
  assert.ok(pick({ ...third, duration: 9.5 })?.ids.includes("4000000000000000901"));
  assert.equal(pick({ ...third, duration: 0 })?.ids.includes("4000000000000000901"), true);

  // On a post's own page, its address is enough.
  assert.ok(pick({ pageUrl: ig("/p/DfNEWEST001/") })?.ids.includes("DfNEWEST001"));
  // No links at all: a length that only one known video has names it.
  assert.ok(pick({ duration: 33.42 })?.ids.includes("DfCLICKED02"));
  // Nothing to tell several videos apart: no guess.
  assert.equal(pick({}), null);
  assert.equal(pick({ duration: 50 }), null);
  assert.equal(pick({ duration: 33.8 }), null);
  assert.equal(pick({ links: [ig("/someone_else/"), ig("/explore/")] }), null);
  // A page with one video needs no clues.
  assert.ok(plain(K.sites.pickVideo(cands.slice(0, 1), { pageUrl: page, links: [] }))?.key);
});

test("a feed keeps its videos when it changes its address in place, not on a page load", () => {
  const keeps = (a, b, loaded = false) => K.sites.keepsList(a, b, loaded);
  const ig = (path) => `https://www.instagram.com${path}`;
  // Scrolling Reels: the address names each reel, and the reels ahead were fetched already.
  assert.equal(keeps(ig("/reels/DfFIRST0001/"), ig("/reels/DfNEXT00002/")), true);
  assert.equal(keeps(ig("/reels/"), ig("/reels/DfFIRST0001/")), true);
  assert.equal(keeps(ig("/"), ig("/p/DfCLICKED02/")), true);
  assert.equal(keeps("https://www.tiktok.com/foryou", "https://www.tiktok.com/@a/video/7300000000000000001"), true);
  // A real page load, a new tab, another site, or a site that isn't a feed: a new list.
  assert.equal(keeps(ig("/reels/DfFIRST0001/"), ig("/reels/DfNEXT00002/"), true), false);
  assert.equal(keeps(null, ig("/reels/DfNEXT00002/")), false);
  assert.equal(keeps(ig("/reels/DfFIRST0001/"), "https://www.tiktok.com/foryou"), false);
  assert.equal(keeps("https://www.youtube.com/watch?v=aaaaaaaaaaa", "https://www.youtube.com/watch?v=bbbbbbbbbbb"), false);
  assert.equal(keeps("https://example.com/a", "https://example.com/b"), false);
});

test("YouTube: the formats become a DASH manifest the app reads", () => {
  const pr = JSON.parse(fixture("youtube/visionos.json"));
  const fmts = pr.streamingData.adaptiveFormats;
  const mpd = K.youtube.buildMpd(fmts, Number(pr.videoDetails.lengthSeconds));
  // The app's DASH parser reads this same file (crates/siler-media, dash tests).
  const snapshot = path.join(here, "fixtures", "youtube", "visionos.mpd");
  if (process.env.UPDATE_SNAPSHOTS) fs.writeFileSync(snapshot, mpd);
  assert.equal(mpd, fs.readFileSync(snapshot, "utf8"));
  const reps = [...mpd.matchAll(/<Representation id="(\d+)"/g)].map((m) => m[1]);
  assert.equal(reps.length, K.youtube.usable(fmts).length);
  assert.ok(reps.includes("137") && reps.includes("140") && reps.includes("251"));
  assert.match(mpd, /mediaPresentationDuration="PT213\.000S"/);
  assert.match(mpd, /<Representation id="137" codecs="avc1\.640028" bandwidth="\d+" width="1920" height="1080" frameRate="25">/);
  assert.match(mpd, /<SegmentBase indexRange="\d+-\d+"><Initialization range="0-\d+"\/><\/SegmentBase>/);
  assert.match(mpd, /<BaseURL>https:\/\/rr1---sn-test\.googlevideo\.com\/videoplayback\?expire=1&amp;itag=137&amp;/);
});

test("YouTube: links without an index, DRC audio and OTF streams are left out", () => {
  const f = (o) => ({ itag: 1, url: "https://x/v", mimeType: 'video/mp4; codecs="avc1"', initRange: { start: "0", end: "9" }, indexRange: { start: "10", end: "19" }, ...o });
  const n = (fmts) => K.youtube.usable(fmts).length;
  assert.equal(n([f({})]), 1);
  assert.equal(n([f({ url: undefined })]), 0);
  assert.equal(n([f({ indexRange: undefined })]), 0);
  assert.equal(n([f({ isDrc: true })]), 0);
  assert.equal(n([f({ type: "FORMAT_STREAM_TYPE_OTF" })]), 0);
  assert.equal(K.youtube.buildMpd([f({ url: undefined })], 10), null);
});

test("YouTube: captions as WebVTT files, without the ones that need a token", () => {
  const pr = JSON.parse(fixture("youtube/visionos.json"));
  const tracks = pr.captions.playerCaptionsTracklistRenderer.captionTracks;
  const subs = plain(K.youtube.captions([...tracks, { baseUrl: "/api/timedtext?v=x&lang=fr&exp=xpe", languageCode: "fr", name: { simpleText: "French" } }]));
  assert.equal(subs.length, tracks.length);
  for (const s of subs) {
    const u = new URL(s.url);
    assert.equal(u.searchParams.get("fmt"), "vtt");
    assert.equal(u.searchParams.has("xosf"), false);
  }
  assert.ok(subs.some((s) => s.label.endsWith("(auto-generated)")));
  assert.ok(subs.some((s) => s.lang === "en" && !s.label.includes("auto")));
});

test("YouTube: the wait for pre-roll ads", () => {
  const ad = (secs, skip) => ({
    adPlacementRenderer: {
      config: { adPlacementConfig: { kind: "AD_PLACEMENT_KIND_START" } },
      renderer: { instreamVideoAdRenderer: { playerVars: `length_seconds=${secs}&x=1`, ...(skip != null ? { skipOffsetMilliseconds: skip } : {}) } },
    },
  });
  assert.equal(K.youtube.adWait({ adPlacements: [ad(15)] }), 15);
  assert.equal(K.youtube.adWait({ adPlacements: [ad(30, 5000), ad(6)] }), 11);
  const mid = { adPlacementRenderer: { config: { adPlacementConfig: { kind: "AD_PLACEMENT_KIND_MILLISECONDS" } }, renderer: { instreamVideoAdRenderer: { playerVars: "length_seconds=20" } } } };
  assert.equal(K.youtube.adWait({ adPlacements: [mid] }), 0);
  assert.equal(K.youtube.adWait({}), 0);
});

test("YouTube: the hand-over carries the manifest, ranges and the client's user agent", () => {
  const pr = JSON.parse(fixture("youtube/visionos.json"));
  const client = K.youtube.CLIENTS.visionos;
  const out = plain(K.youtube.handOver({ pr }, client, K.youtube.watchUrl("dQw4w9WgXcQ"), null));
  const item = out.item;
  assert.equal(item.url, "https://www.youtube.com/watch?v=dQw4w9WgXcQ");
  assert.equal(item.user_agent, client.context.client.userAgent);
  assert.equal(item.media.site, "youtube");
  assert.equal(item.media.manifest.kind, "dash");
  assert.equal(item.media.chunk_bytes, 10 << 20);
  assert.equal(item.media.not_before_ms, null);
  assert.match(item.media.title, /Never Gonna Give You Up/);
  assert.ok(item.media.subtitles.length >= 1);
  const live = plain(K.youtube.handOver({ pr: { ...pr, videoDetails: { ...pr.videoDetails, isLive: true } } }, client, "u", null));
  assert.match(live.error, /live/);
});

test("YouTube: a live stream goes over as its HLS playlist, to be recorded", () => {
  // Recorded from ios_producer (scrubbed): live answers carry no adaptive formats, only HLS.
  const pr = JSON.parse(fixture("youtube/live_ios_producer.json"));
  const client = K.youtube.CLIENTS.ios_producer;
  const out = plain(K.youtube.handOver({ pr }, client, K.youtube.watchUrl("tP8etKB7IIk"), null));
  assert.equal(out.live, true);
  assert.match(out.item.url, /^https:\/\/manifest\.googlevideo\.com\/.*\.m3u8$/);
  assert.equal(out.item.page_url, "https://www.youtube.com/watch?v=tP8etKB7IIk");
  assert.equal(out.item.user_agent, client.context.client.userAgent);
  // No inline manifest: the app sees an .m3u8 and records it until Finish.
  assert.equal(out.item.media.manifest, undefined);
  assert.equal(out.item.media.title, "A news channel, live");
  // Without a playlist, the kind says so; nothing reaches users in English from here.
  const bare = { ...pr, streamingData: { ...pr.streamingData, hlsManifestUrl: null } };
  assert.deepEqual(plain(K.youtube.handOver({ pr: bare }, client, "u", null)), { error: "live_no_url" });
});

test("YouTube: refusals are told apart, facts about the video first", () => {
  // botcheck.json is recorded (tv_samsung from a machine YouTube didn't trust); the others are
  // hand-made in the shape of YouTube's answers (they need a login or a scheduled premiere).
  const pr = (f) => JSON.parse(fixture(`youtube/${f}.json`));
  const why = (...files) => plain(K.youtube.failure(files.map((f) => ({ name: "x", pr: pr(f) }))));
  assert.deepEqual(why("botcheck"), { kind: "bot" });
  assert.deepEqual(why("upcoming"), { kind: "upcoming" });
  assert.deepEqual(why("members"), { kind: "members" });
  assert.deepEqual(why("age"), { kind: "age" });
  assert.deepEqual(why("drm_all"), { kind: "drm" });
  // One client bot-checked, another says members-only: the members answer is the true one.
  assert.deepEqual(why("botcheck", "members"), { kind: "members" });
  assert.deepEqual(why("botcheck", "upcoming"), { kind: "upcoming" });
  // An unknown refusal keeps YouTube's own words; nothing at all is "no formats".
  const odd = { playabilityStatus: { status: "ERROR", reason: "Video unavailable" } };
  assert.deepEqual(plain(K.youtube.failure([{ pr: odd }])), { kind: "says", reason: "Video unavailable" });
  assert.deepEqual(plain(K.youtube.failure([{ pr: null }])), { kind: "no_formats" });
  // An all-DRM answer hands nothing over and says why.
  assert.deepEqual(plain(K.youtube.handOver({ pr: pr("drm_all") }, K.youtube.CLIENTS.visionos, "u", null)), { error: "drm" });
});

test("YouTube: the clients are asked in order, ios_producer last", () => {
  assert.deepEqual(plain(K.youtube.clients().map((c) => c.name)), ["tv_samsung", "visionos", "ios_producer"]);
  const c = K.youtube.CLIENTS.ios_producer;
  assert.equal(c.js, false);
  assert.equal(c.cookies, false);
  assert.equal(c.number, 92);
});

test("YouTube: a Short scrolled to in the Shorts feed keeps its name", () => {
  // TV clients answer without a title, and after the Shorts feed moves to a video in place
  // the page holds no player answer of its own for it: the tab's title names it.
  const pr = JSON.parse(fixture("youtube/visionos.json"));
  const untitled = { ...pr, videoDetails: { ...pr.videoDetails, title: undefined } };
  const client = K.youtube.CLIENTS.visionos;
  const url = K.youtube.watchUrl("dQw4w9WgXcQ");
  assert.equal(plain(K.youtube.handOver({ pr: untitled }, client, url, null, "A Short's own title")).item.media.title, "A Short's own title");
  // The answers' own title comes first.
  assert.match(plain(K.youtube.handOver({ pr }, client, url, null, "Tab title")).item.media.title, /Never Gonna Give You Up/);
  assert.equal(plain(K.youtube.handOver({ pr: untitled }, client, url, { videoDetails: { title: "Page title" } }, "Tab title")).item.media.title, "Page title");
});

test("YouTube: the player API is asked with each client's own user agent", async () => {
  // page.js, run against a stand-in watch page. YouTube refuses the TV client when it
  // arrives with a desktop browser's user agent ("The page needs to be reloaded").
  const sent = [];
  const page = {
    URL,
    URLSearchParams,
    TextEncoder,
    crypto,
    location: { origin: "https://www.youtube.com" },
    window: { ytcfg: { get: (k) => ({ VISITOR_DATA: "visitor", STS: 20000 })[k] } },
    document: { cookie: "", getElementById: () => null, querySelector: () => null },
    fetch: async (url, init) => {
      sent.push({ url, headers: init?.headers || {} });
      return { ok: true, status: 200, json: async () => ({ playabilityStatus: { status: "OK" }, streamingData: { adaptiveFormats: [] } }) };
    },
  };
  const ctx = vm.createContext(page);
  vm.runInContext(fs.readFileSync(path.join(ext, "media/youtube/page.js"), "utf8"), ctx, { filename: "page.js" });
  const clients = K.youtube.clients();
  const out = await ctx.silerYouTubeInPage({ videoId: "dQw4w9WgXcQ", clients: plain(clients), libs: {}, cached: null });
  assert.equal(out.ok, true, out.error);
  const asks = sent.filter((s) => s.url.includes("/youtubei/v1/player"));
  assert.equal(asks.length, clients.length);
  clients.forEach((c, i) => {
    assert.equal(asks[i].headers["X-YouTube-Client-Name"], String(c.number));
    assert.equal(asks[i].headers["User-Agent"], c.context.client.userAgent, c.name);
  });
});

test("YouTube: the player script fetched for the challenges is the TV variant, as yt-dlp's default", async () => {
  // The main variant of player 05a4ffc0 and later has top-level code (`new X`) that the
  // ejs solver runs after stripping the inheritance calls it needs, so it throws
  // "a.addOnDisposeCallback is not a function" and no link is finished. The TV variant of
  // the same player solves; yt-dlp 2026.11.23 made it the default for that reason.
  const fetched = [];
  const bodies = [];
  const page = {
    URL,
    URLSearchParams,
    TextEncoder,
    crypto,
    location: { origin: "https://www.youtube.com" },
    window: {
      ytcfg: {
        get: (k) => ({ VISITOR_DATA: "visitor", PLAYER_JS_URL: "/s/player/b485e332/player_ias.vflset/en_US/base.js" })[k],
      },
    },
    document: { cookie: "", getElementById: () => null, querySelector: () => null },
    fetch: async (url, init) => {
      if (url.includes("/youtubei/v1/player")) {
        bodies.push(JSON.parse(init.body));
        return { ok: true, status: 200, json: async () => ({ playabilityStatus: { status: "OK" }, streamingData: { adaptiveFormats: [] } }) };
      }
      fetched.push(url);
      return { ok: true, status: 200, text: async () => "var x={signatureTimestamp:20779,autonavState:1};" };
    },
  };
  const ctx = vm.createContext(page);
  vm.runInContext(fs.readFileSync(path.join(ext, "media/youtube/page.js"), "utf8"), ctx, { filename: "page.js" });
  const out = await ctx.silerYouTubeInPage({ videoId: "dQw4w9WgXcQ", clients: plain(K.youtube.clients()), libs: {}, cached: null });
  assert.equal(out.ok, true, out.error);
  assert.deepEqual(fetched, ["https://www.youtube.com/s/player/b485e332/tv-player-ias.vflset/tv-player-ias.js"]);
  assert.equal(out.playerUrl, fetched[0]);
  // The timestamp read from that script goes along with the clients that run player code.
  assert.ok(bodies.some((b) => b.playbackContext.contentPlaybackContext.signatureTimestamp === 20779));
});

/** page.js against a stand-in watch page whose ytcfg says `cfg`; records what it fetched and the API bodies it sent. */
async function runYouTubePage(cfg, cached = null) {
  const fetched = [];
  const bodies = [];
  const page = {
    URL,
    URLSearchParams,
    TextEncoder,
    crypto,
    location: { origin: "https://www.youtube.com" },
    window: { ytcfg: { get: (k) => ({ VISITOR_DATA: "visitor", PLAYER_JS_URL: "/s/player/b485e332/player_es6.vflset/en_US/base.js", ...cfg })[k] } },
    document: { cookie: "", getElementById: () => null, querySelector: () => null },
    fetch: async (url, init) => {
      if (url.includes("/youtubei/v1/player")) {
        bodies.push(JSON.parse(init.body));
        return { ok: true, status: 200, json: async () => ({ playabilityStatus: { status: "OK" }, streamingData: { adaptiveFormats: [] } }) };
      }
      fetched.push(url);
      return { ok: true, status: 200, text: async () => "var x={signatureTimestamp:20779,autonavState:1};" };
    },
  };
  const ctx = vm.createContext(page);
  vm.runInContext(fs.readFileSync(path.join(ext, "media/youtube/page.js"), "utf8"), ctx, { filename: "page.js" });
  const out = await ctx.silerYouTubeInPage({ videoId: "dQw4w9WgXcQ", clients: plain(K.youtube.clients()), libs: {}, cached });
  assert.equal(out.ok, true, out.error);
  const sts = bodies.map((b) => b.playbackContext.contentPlaybackContext.signatureTimestamp);
  return { out, fetched, sts };
}

const TV_PLAYER = "https://www.youtube.com/s/player/b485e332/tv-player-ias.vflset/tv-player-ias.js";

test("YouTube: the signature timestamp sent is the one of the player script that solves, not the page's", async () => {
  // A page served a `tcl` variant carries an 8-digit STS (the usual one with `001` after
  // it). Players with different STS give different answers to the same challenge, so
  // sending it along with links finished by the TV player's code ("The page needs to be
  // reloaded") would mismatch; the TV script's own timestamp goes.
  const { fetched, sts } = await runYouTubePage({ STS: 20779001 });
  assert.deepEqual(fetched, [TV_PLAYER]);
  // The clients that run player code send it (ios_producer, which doesn't, sends none).
  assert.ok(sts.some((s) => s === 20779));
  assert.ok(!sts.includes(20779001));
});

test("YouTube: a player cached with its timestamp is not fetched again for it", async () => {
  const { fetched, sts } = await runYouTubePage({ STS: 20779001 }, { url: TV_PLAYER, code: "preprocessed", sts: 20779 });
  assert.deepEqual(fetched, []);
  assert.ok(sts.some((s) => s === 20779));
  assert.ok(!sts.includes(20779001));
});

test("YouTube: with no player script to read, the page's own timestamp is the fallback", async () => {
  const { sts } = await runYouTubePage({ STS: 20000, PLAYER_JS_URL: "" });
  assert.ok(sts.some((s) => s === 20000));
});
