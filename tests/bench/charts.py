# Draws the README charts from results.json: each as a light and a dark SVG, for GitHub's
# <picture> with prefers-color-scheme. Self-contained: no fonts, scripts or links.
import json, math, os

HERE = os.path.dirname(os.path.abspath(__file__))
OUT = os.path.normpath(os.path.join(HERE, "..", "..", "docs", "charts"))
R = json.load(open(os.path.join(HERE, "results.json")))
MB = 1e6

# Three series, the validated default slots 1 (blue), 2 (orange) and 3 (aqua), which pass all pairs in
# both modes; dark steps checked against GitHub's #0d1117. Orange and aqua are under 3:1 on white, so
# every mark carries a text label.
THEMES = {
    "light": {"ink": "#191919", "ink2": "#666666", "grid": "#e7e7e7", "axis": "#c2c2c2", "ring": "#ffffff",
              "ct": "#257de0", "ow": "#f47230", "lc": "#00b894"},
    "dark": {"ink": "#efefef", "ink2": "#9c9c9c", "grid": "#303030", "axis": "#474747", "ring": "#0d1117",
             "ct": "#338ced", "ow": "#e76624", "lc": "#00a888"},
}
FONT = "-apple-system, BlinkMacSystemFont, 'Segoe UI', 'Noto Sans', Helvetica, Arial, sans-serif"
W = 800


def esc(s):
    return str(s).replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;")


def text(x, y, s, fill, size=13, anchor="start", weight=400, extra=""):
    return f'<text x="{x:.1f}" y="{y:.1f}" fill="{fill}" font-size="{size}" font-weight="{weight}" text-anchor="{anchor}"{extra}>{esc(s)}</text>'


def svg(h, body, title, desc):
    return (f'<svg xmlns="http://www.w3.org/2000/svg" width="{W}" height="{h}" viewBox="0 0 {W} {h}" role="img" '
            f'aria-labelledby="t d" font-family="{FONT}" style="font-variant-numeric: tabular-nums">'
            f'<title id="t">{esc(title)}</title><desc id="d">{esc(desc)}</desc>{body}</svg>\n')


def mb(v):
    """Bytes as MB, with as many digits as make sense."""
    m = v / MB
    if m >= 1000:
        return f"{m / 1000:.2f} GB"
    if m >= 100:
        return f"{m:.0f} MB"
    if m >= 10:
        return f"{m:.0f} MB"
    return f"{m:.1f} MB"


def header(t, title, sub, legend=None):
    out = text(24, 34, title, t["ink"], 18, weight=600) + text(24, 56, sub, t["ink2"], 13)
    if legend:
        x = 24
        for name, color in legend:
            out += f'<rect x="{x}" y="72" width="12" height="12" rx="3" fill="{color}"/>' + text(x + 18, 82.5, name, t["ink2"], 13)
            x += 18 + 8 * len(name) + 28
    return out


def bars_chart(theme, name, title, sub, rows, note):
    """Horizontal bars on a linear scale, one row per app, the value at the tip."""
    t = THEMES[theme]
    left, right, top, band = 210, W - 110, 96, 44
    vmax = max(v for _, v, _ in rows)
    step = 10 ** math.floor(math.log10(vmax))
    for m in (1, 2, 2.5, 5, 10):
        if vmax / (step * m) <= 6:
            step *= m
            break
    ticks = [i * step for i in range(math.ceil(vmax / step) + 1)]
    scale = lambda v: left + (right - left) * v / ticks[-1] if ticks[-1] else left
    h = top + band * len(rows) + 64
    body = header(t, title, sub)
    for v in ticks:
        x = scale(v)
        body += f'<line x1="{x:.1f}" x2="{x:.1f}" y1="{top - 6}" y2="{top + band * len(rows)}" stroke="{t["grid"] if v else t["axis"]}" stroke-width="1"/>'
        body += text(x, top + band * len(rows) + 20, mb(v) if v else "0", t["ink2"], 12, "middle")
    for i, (label, v, color) in enumerate(rows):
        y = top + i * band + (band - 24) / 2
        w = max(scale(v) - left, 1.5)
        r = min(4, w / 2)
        # Square at the baseline, rounded at the data end.
        body += (f'<path d="M{left},{y} h{w - r:.2f} a{r},{r} 0 0 1 {r},{r} v{24 - 2 * r} a{r},{r} 0 0 1 {-r},{r} h{-(w - r):.2f} z" fill="{t[color]}"/>')
        body += text(left - 12, y + 16.5, label, t["ink"], 14, "end", 500)
        body += text(left + w + 8, y + 16.5, mb(v), t["ink"], 14, weight=600)
    body += text(24, h - 14, note, t["ink2"], 12)
    return svg(h, body, title, sub + ". " + "; ".join(f"{l}: {mb(v)}" for l, v, _ in rows))


def lines_chart(theme, name, title, sub, xs, series, fmt, log=False, ymin=None, ymax=None, note="", ylabel=""):
    """Lines over the concurrency levels, at even steps; values at the line ends, and at points named in `marks`."""
    t = THEMES[theme]
    left, right, top, bottom = 84, W - 150, 104, 300
    h = bottom + 80
    allv = [v for s in series for v in s["values"] if v is not None]
    lo = ymin if ymin is not None else (min(allv) if log else 0)
    hi = ymax if ymax is not None else max(allv)
    if log:
        lo, hi = 10 ** math.floor(math.log10(lo)), 10 ** math.ceil(math.log10(hi))
        f = lambda v: bottom - (bottom - top) * (math.log10(v) - math.log10(lo)) / (math.log10(hi) - math.log10(lo))
        ticks = [10 ** e for e in range(round(math.log10(lo)), round(math.log10(hi)) + 1)]
    else:
        step = 10 ** math.floor(math.log10(hi / 4))
        for m in (1, 2, 2.5, 5, 10):
            if hi / (step * m) <= 5:
                step *= m
                break
        hi = math.ceil(hi / step) * step
        ticks = [lo + i * step for i in range(int((hi - lo) / step) + 1)]
        f = lambda v: bottom - (bottom - top) * (v - lo) / (hi - lo)
    pad = 130 if len(xs) == 2 else 30  # room for the start labels when there are only two points
    xpos = lambda i: left + pad + (right - left - 2 * pad) * i / (len(xs) - 1)
    body = header(t, title, sub, [(s["name"], t[s["color"]]) for s in series])
    for v in ticks:
        y = f(v)
        body += f'<line x1="{left}" x2="{right}" y1="{y:.1f}" y2="{y:.1f}" stroke="{t["axis"] if v == ticks[0] else t["grid"]}" stroke-width="1"/>'
        body += text(left - 10, y + 4, fmt(v, True), t["ink2"], 12, "end")
    if ylabel:
        body += text(left - 10, top - 14, ylabel, t["ink2"], 12, "end")
    for i, x in enumerate(xs):
        body += text(xpos(i), bottom + 22, str(x), t["ink2"], 12, "middle")
    body += text((left + right) / 2, bottom + 42, "chats streaming at the same time", t["ink2"], 12, "middle")
    ends = []
    for s in series:
        pts = [(xpos(i), f(v)) for i, v in enumerate(s["values"]) if v is not None]
        c = t[s["color"]]
        body += f'<polyline points="{" ".join(f"{x:.1f},{y:.1f}" for x, y in pts)}" fill="none" stroke="{c}" stroke-width="2" stroke-linejoin="round" stroke-linecap="round"/>'
        for x, y in pts:
            body += f'<circle cx="{x:.1f}" cy="{y:.1f}" r="4.5" fill="{c}" stroke="{t["ring"]}" stroke-width="2"/>'
        for i in s.get("marks", []):
            v = s["values"][i]
            body += text(xpos(i), f(v) + (s.get("mark_dy", -12)), fmt(v, False), t["ink"], 12, "middle", 600)
        ends.append([pts[-1][1], s, pts[-1]])
    # With two points, the first values sit left of the line starts, kept 18 px apart.
    if len(xs) == 2:
        starts = sorted([[f(s["values"][0]), s] for s in series if s["values"][0] is not None], key=lambda e: e[0])
        for a, b in zip(starts, starts[1:]):
            if b[0] - a[0] < 18:
                b[0] = a[0] + 18
        for y, s in starts:
            body += text(xpos(0) - 14, y + 4, fmt(s["values"][0], False), t["ink"], 13, "end", 600)
    # End labels, kept 34 px apart.
    ends.sort(key=lambda e: e[0])
    for a, b in zip(ends, ends[1:]):
        if b[0] - a[0] < 34:
            b[0] = a[0] + 34
    for y, s, (px, py) in ends:
        v = [v for v in s["values"] if v is not None][-1]
        body += text(px + 14, y - 2, fmt(v, False), t["ink"], 13, weight=600)
        body += text(px + 14, y + 13, s["name"], t["ink2"], 12)
    if note:
        body += text(24, h - 8, note, t["ink2"], 12)
    desc = sub + ". " + "; ".join(f'{s["name"]}: ' + ", ".join(f"{x}: {fmt(v, False) if v is not None else 'none'}" for x, v in zip(xs, s["values"])) for s in series)
    return svg(h, body, title, desc)


def write(name, make):
    os.makedirs(OUT, exist_ok=True)
    for theme in THEMES:
        p = os.path.join(OUT, f"{name}{'-dark' if theme == 'dark' else ''}.svg")
        open(p, "w").write(make(theme))
        print(p)


def main():
    A = R["apps"]
    ct, ow, lc, lcmin = A["chattower"], A["openwebui"], A["librechat"], A["librechat-minimal"]
    levels = [1, 10]
    lv = lambda app, key, agg=max: [agg(app["by_concurrency"][str(n)][key]) if str(n) in app["by_concurrency"] else None for n in levels]

    idle = lambda app: app["idle"]["median"]["current"]
    write("idle-memory", lambda th: bars_chart(
        th, "idle-memory", "Memory at rest",
        "Container memory after a restart, idle, median of 60 s",
        [("ChatTower", idle(ct), "ct"), ("Open WebUI", idle(ow), "ow"),
         ("LibreChat, app + MongoDB", idle(lcmin), "lc"), ("LibreChat, full compose", idle(lc), "lc")],
        "cgroup memory.current, page cache included; LibreChat summed over its containers. Details: docs/comparison.md"))

    peak = lambda app: [v / MB if v is not None else None for v in lv(app, "peak_memory")]
    mfmt = lambda v, tick: (f"{v:g} MB" if v < 1000 else f"{v / 1000:g} GB") if tick else (f"{v:.0f} MB" if v < 1000 else f"{v / 1000:.2f} GB") if v >= 10 else f"{v:.1f} MB"
    write("peak-memory", lambda th: lines_chart(
        th, "peak-memory", "Peak memory under load",
        "Highest memory while 1 or 10 chats stream at once, worst of 2 runs, log scale",
        levels, [{"name": "LibreChat", "color": "lc", "values": peak(lc)},
                 {"name": "Open WebUI", "color": "ow", "values": peak(ow)},
                 {"name": "ChatTower", "color": "ct", "values": peak(ct)}],
        mfmt, log=True, note="cgroup memory.peak per 60 s run. LibreChat: its full compose stack, all containers together."))

    import statistics
    cpu = lambda app: [statistics.mean(x) * 1000 if x and None not in x else None for x in
                       [app["by_concurrency"][str(n)]["cpu_seconds_per_reply"] if str(n) in app["by_concurrency"] else None for n in levels]]
    cfmt = lambda v, tick: f"{v:g} ms" if tick else (f"{v:.0f} ms" if v >= 10 else f"{v:.1f} ms")
    write("cpu-per-reply", lambda th: lines_chart(
        th, "cpu-per-reply", "CPU time per reply",
        "CPU used for each 300-token streamed reply, mean of 2 runs, log scale",
        levels, [{"name": "LibreChat", "color": "lc", "values": cpu(lc)},
                 {"name": "Open WebUI", "color": "ow", "values": cpu(ow)},
                 {"name": "ChatTower", "color": "ct", "values": cpu(ct)}],
        cfmt, log=True, note="cgroup cpu.stat usage_usec over each run, divided by the replies completed. LibreChat: full compose stack."))


main()
