"""Draws docs/benchmark-light.svg and -dark.svg with the big files of the comparison
on GitHub's machines, every program at the most connections it allows. Used by benchmark.py.
"""
import statistics
from pathlib import Path

DOCS = Path(__file__).resolve().parent.parent / "docs"
SHOWN = {
    "Same, with a 1 GB file": "Site limits each connection, 1 GB",
    "Same, with a 3 GB file": "Site limits each connection, 3 GB",
    "Same, with a 10 GB file": "Site limits each connection, 10 GB",
    "Same, and 1 in 5 connections is very slow, 3 GB": "Same, 1 in 5 connections very slow, 3 GB",
    "Your own connection is the limit (1 Gbit/s), 10 GB": "Your own line is the limit (1 Gbit/s), 10 GB",
    "Nothing limits the speed, 3 GB": "Nothing limits the speed, 3 GB",
    "Nothing limits the speed, 10 GB": "Nothing limits the speed, 10 GB",
    "Android Studio, Google, 1.2 GB": "Real site: Google, 1.2 GB",
}
THEMES = {
    "light": {"bg": "#ffffff", "text": "#1c1c1c", "soft": "#5f5f5f", "line": "#dcdcdc", "bar": "#b4b4b4", "accent": "#96522f"},
    "dark": {"bg": "#161616", "text": "#ececec", "soft": "#a3a3a3", "line": "#363636", "bar": "#6b6b6b", "accent": "#d98d6b"},
}
COLUMN, GAP, LEFT, ROW, BAR, HEAD = 420, 40, 152, 24, 14, 34


def bar(x, y, w, colour):
    r = min(4, w / 2)
    return f'<path fill="{colour}" d="M{x} {y}h{w - r:.1f}a{r} {r} 0 0 1 {r} {r}v{BAR - 2 * r}a{r} {r} 0 0 1 -{r} {r}h-{w - r:.1f}z"/>'


def panel(title, times, x, y, c):
    out = [f'<text x="{x}" y="{y + 14}" font-weight="600" fill="{c["text"]}">{title}</text>']
    good = {n: [t for t in ts if t] for n, ts in times.items()}
    middle = {n: statistics.median(ts) if ts else float("inf") for n, ts in good.items()}
    scale = (COLUMN - LEFT - 62) / max(statistics.median(ts) for ts in good.values() if ts)
    top = y + HEAD
    for i, (name, m) in enumerate(sorted(middle.items(), key=lambda p: p[1])):
        own = name == "Wormhole"
        row, weight = top + i * ROW, ' font-weight="600"' if own else ""
        ink = c["text"] if own else c["soft"]
        out.append(f'<text x="{x + LEFT - 10}" y="{row + 11.5}" text-anchor="end"{weight} fill="{ink}">{name}</text>')
        if not good[name]:
            out.append(f'<text x="{x + LEFT + 8}" y="{row + 11.5}" fill="{ink}">not finished</text>')
            continue
        out.append(bar(x + LEFT, row, m * scale, c["accent" if own else "bar"]))
        out.append(f'<text x="{x + LEFT + m * scale + 8:.1f}" y="{row + 11.5}"{weight} fill="{ink}">{m:.1f} s</text>')
    out.append(f'<path stroke="{c["line"]}" d="M{x + LEFT - .5} {top - 4}V{top + len(middle) * ROW - 6}"/>')
    return out


def draw(tests):
    results = {title: tests[t]["seconds"] for t, title in SHOWN.items()}
    step = HEAD + ROW * len(next(iter(results.values()))) + 26
    rows = (len(results) + 1) // 2
    width, height = 2 * COLUMN + GAP + 48, rows * step + 62
    for theme, c in THEMES.items():
        out = [
            f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {width} {height}" width="{width}" height="{height}" role="img" '
            'font-family="Segoe UI, system-ui, sans-serif" font-size="13">',
            "<title>Download times of Wormhole and other download managers. docs/BENCHMARKS.md has the same figures.</title>",
            f'<rect width="{width}" height="{height}" rx="8" fill="{c["bg"]}"/>',
            f'<text x="24" y="34" fill="{c["soft"]}">Seconds to finish the download, shorter is better. Each group has its own scale, starting at zero.</text>',
        ]
        for i, (title, times) in enumerate(results.items()):
            out += panel(title, times, 24 + (i % 2) * (COLUMN + GAP), 58 + i // 2 * step, c)
        (DOCS / f"benchmark-{theme}.svg").write_text("\n".join(out) + "\n</svg>\n", encoding="utf-8", newline="\n")
