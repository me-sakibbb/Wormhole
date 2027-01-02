"""Looks up public pages of many sites and lists what Wormhole finds there. Downloads nothing.

    cargo build --profile fast -p wormhole-media --example look
    python scripts/sites.py [part of an address]

Run it on a home connection, because many sites refuse data centres. Pages vanish: if one fails,
open it in a browser before blaming Wormhole. Most addresses come from the tests of yt-dlp.
"""
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

LOOK = Path(__file__).parent.parent / "target" / "fast" / "examples" / "look.exe"
SITES = """
https://www.youtube.com/watch?v=jNQXAC9IVRw
https://www.youtube.com/playlist?list=PLrAXtmErZgOeiKm4sgNOknGvNjby9efdf
https://vimeo.com/76979871
https://www.dailymotion.com/video/x5kesuj
https://www.tiktok.com/@barudakhb_/video/6984138651336838402
https://www.instagram.com/reel/Chunk8-jurw/
https://twitter.com/captainamerica/status/719944021058060289
https://www.facebook.com/cnn/videos/10155529876156509/
https://www.reddit.com/r/aww/comments/90bu6w/heat_index_was_110_degrees_so_we_offered_him_a/
https://www.twitch.tv/spamfish/videos?filter=all
https://bsky.app/profile/bsky.app/post/3l3vgf77uco2g
https://www.pinterest.com/pin/664281013778109217/
https://www.linkedin.com/posts/the-mathworks_2_what-is-mathworks-cloud-center-activity-7151241570371948544-4Gu7
https://vk.com/video205387401_165548505
https://www.bilibili.com/video/BV13x41117TL
https://rumble.com/embed/v5pv5f
https://odysee.com/@gardeningincanada:b/plants-i-will-never-grow-again.-the:e
https://peertube2.cpy.re/w/122d093a-1ede-43bd-bd34-59d2931ffc5e
https://streamable.com/dnd1
https://imgur.com/A61SaA1
https://9gag.com/gag/ae5Ag7B
https://coub.com/view/5u5n1
https://medal.tv/games/valorant/clips/jTBFnLKdLy15K
https://www.loom.com/share/43d05f362f734614a2e81b4694a3a523
https://store.steampowered.com/app/105600
https://www.ted.com/talks/candace_parker_how_to_break_down_barriers_and_not_accept_limits
https://edition.cnn.com/2024/06/11/politics/video/inmates-vote-jail-nevada-murray-dnt-ac360-digvid
http://www.bbc.com/travel/story/20150625-sri-lankas-spicy-secret
https://balkans.aljazeera.net/videos/2021/11/6/djokovic-usao-u-finale-mastersa-u-parizu
https://www.arte.tv/pl/videos/RC-014123/arte-reportage/
https://archive.org/details/Cops1922
https://commons.wikimedia.org/wiki/File:Big_Buck_Bunny_4K.webm
https://support.wistia.com/en/articles/8233354-embedding-your-media
https://soundcloud.com/jaimemf/youtube-dl-test-video-a-y-baw/s-8Pjrp
https://relapsealumni.bandcamp.com/track/hail-to-fire
http://www.mixcloud.com/dholbach/uploads/
https://audioboom.com/posts/7398103-asim-chaudhry
https://podcasts.apple.com/us/podcast/207-whitney-webb-returns/id1135137367?i=1000482637777
https://www.npr.org/2022/03/15/1084896560/bonobo-tiny-desk-home-concert
https://www.theguardian.com/news/audio/2023/nov/03/we-are-just-getting-started-the-plastic-eating-bacteria-that-could-change-the-world-podcast
https://devstreaming-cdn.apple.com/videos/streaming/examples/img_bipbop_adv_example_ts/master.m3u8
https://dash.akamaized.net/akamai/bbb_30fps/bbb_30fps.mpd
https://test-streams.mux.dev/x36xhzz/x36xhzz.m3u8
https://www.dropbox.com/s/nelirfsxnmcfbfh/youtube-dl%20test%20video%20%27%C3%A4%22BaW_jenozKc.mp4?dl=1
https://drive.google.com/file/d/0ByeS4oOUV-49Zzh4R1J6R09zazQ/edit?pli=1
https://webtorrent.io/torrents/big-buck-bunny.torrent
""".split()


def look(address):
    try:
        r = subprocess.run([LOOK, address], capture_output=True, text=True, encoding="utf-8", timeout=90, stdin=subprocess.DEVNULL)
    except subprocess.TimeoutExpired:
        return address, False, "no answer within 90 s"
    return address, r.returncode == 0, (r.stdout + r.stderr).strip().replace("\n", " ")[:230]


sys.stdout.reconfigure(encoding="utf-8")
wanted = [s for s in SITES if all(a in s for a in sys.argv[1:])]
with ThreadPoolExecutor(6) as pool:
    found = list(pool.map(look, wanted))
for address, ok, what in sorted(found, key=lambda f: f[1]):
    print("found " if ok else "FAILED", address[:80], "|", what)
print(f"{sum(ok for _, ok, _ in found)} of {len(found)} found")
