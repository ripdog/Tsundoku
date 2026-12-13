"""Draws the Tsundoku icon (a stack of books) as SVG and Android vector drawables."""
import sys

def rrect(x, y, w, h, r):
    if r == 0:
        return f"M{x:g},{y:g}h{w:g}v{h:g}h{-w:g}z"
    return (f"M{x+r:g},{y:g}h{w-2*r:g}a{r:g},{r:g} 0 0 1 {r:g},{r:g}v{h-2*r:g}"
            f"a{r:g},{r:g} 0 0 1 {-r:g},{r:g}h{-(w-2*r):g}a{r:g},{r:g} 0 0 1 {-r:g},{-r:g}"
            f"v{-(h-2*r):g}a{r:g},{r:g} 0 0 1 {r:g},{-r:g}z")

def ellipse(cx, cy, rx, ry):
    return f"M{cx-rx:g},{cy:g}a{rx:g},{ry:g} 0 1 0 {2*rx:g},0a{rx:g},{ry:g} 0 1 0 {-2*rx:g},0z"

# (path, colour, alpha); groups are (rotation, pivot, [shapes]).
def spine(x, y, w, h, body, shade, band, band_inset, label=None):
    shapes = [
        (rrect(x, y, w, h, 2), body, 1),
        (rrect(x, y + h - 2.2, w, 2.2, 1.1), shade, 1),
        (rrect(x + 1.5, y + 0.9, w - 3, 0.9, 0.45), "#ffffff", 0.28),
        (rrect(x + band_inset, y, 1.7, h, 0), band, 1),
        (rrect(x + w - band_inset - 1.7, y, 1.7, h, 0), band, 1),
    ]
    if label:
        lw, colour, alpha = label
        shapes.append((rrect(x + (w - lw) / 2, y + h / 2 - 2.4, lw, 4.2, 0.8), colour, alpha))
    return shapes

books = [
    (ellipse(54, 77.2, 27, 2.6), "#000000", 0.28),
    *spine(29, 63.5, 50, 12.5, "#d4533a", "#b0402b", "#f3c35b", 4, label=(18, "#f7ebd3", 1)),
    # Fore-edge out: the pages between the boards.
    (rrect(32, 52.5, 45, 11, 2), "#2e8a7f", 1),
    (rrect(32, 54.3, 42.8, 7.4, 0), "#f8efdc", 1),
    (rrect(32, 56.6, 42.8, 0.6, 0), "#ddcaa6", 1),
    (rrect(32, 58.9, 42.8, 0.6, 0), "#ddcaa6", 1),
    *spine(31, 42.5, 42, 10, "#e8a83c", "#c78a26", "#7d4f1a", 3.6, label=(16, "#7d4f1a", 0.85)),
]
top = [
    *spine(35, 32.5, 38, 10, "#f1e6d0", "#d6c6a6", "#2b4a7a", 3.6),
    ("M56,42.5h3.4v9l-1.7,-1.7l-1.7,1.7z", "#d4533a", 1),
]
art = books + [(-5, (54, 38), top)]

def svg_shapes(items, indent="    "):
    out = []
    for item in items:
        if len(item) == 3 and isinstance(item[2], list):
            angle, (px, py), inner = item
            out.append(f'{indent}<g transform="rotate({angle} {px} {py})">')
            out += svg_shapes(inner, indent + "  ")
            out.append(f"{indent}</g>")
        else:
            d, colour, alpha = item
            extra = f' fill-opacity="{alpha}"' if alpha != 1 else ""
            out.append(f'{indent}<path d="{d}" fill="{colour}"{extra}/>')
    return out

def svg(scale):
    lines = [
        '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 108 108" width="108" height="108">',
        "  <!-- Tsundoku: a pile of books waiting to be read. Drawn by packaging/icon/draw.py. -->",
        "  <defs>",
        '    <linearGradient id="bg" x1="0" y1="0" x2="1" y2="1">',
        '      <stop offset="0" stop-color="#34558c"/>',
        '      <stop offset="1" stop-color="#1b2c4e"/>',
        "    </linearGradient>",
        "  </defs>",
        '  <rect x="4" y="4" width="100" height="100" rx="22" fill="url(#bg)"/>',
        f'  <g transform="translate(54 54) scale({scale}) translate(-54 -54)">',
    ]
    lines += svg_shapes(art)
    lines += ["  </g>", "</svg>", ""]
    return "\n".join(lines)

def argb(colour, alpha=1):
    return "#" + f"{round(alpha*255):02X}" + colour[1:].upper()

def vector_shapes(items, indent="    ", mono=False):
    out = []
    for item in items:
        if len(item) == 3 and isinstance(item[2], list):
            angle, (px, py), inner = item
            out.append(f'{indent}<group android:rotation="{angle}" android:pivotX="{px}" android:pivotY="{py}">')
            out += vector_shapes(inner, indent + "    ", mono)
            out.append(f"{indent}</group>")
        else:
            d, colour, alpha = item
            if mono:
                # One silhouette: the books, without the shadow and the details on them.
                if colour == "#000000" or alpha != 1:
                    continue
                colour = "#ffffff"
            out.append(f'{indent}<path android:fillColor="{argb(colour, alpha)}" android:pathData="{d}" />')
    return out

def vector(items, comment, mono=False, size=108, scale=1):
    lines = [
        '<?xml version="1.0" encoding="utf-8"?>',
        f"<!-- {comment} Drawn by packaging/icon/draw.py. -->",
        '<vector xmlns:android="http://schemas.android.com/apk/res/android"',
        f'    android:width="{size}dp" android:height="{size}dp"',
        '    android:viewportWidth="108" android:viewportHeight="108">',
    ]
    body = vector_shapes(items, "        " if scale != 1 else "    ", mono)
    if scale != 1:
        lines.append(f'    <group android:scaleX="{scale}" android:scaleY="{scale}" android:pivotX="54" android:pivotY="54">')
        lines += body
        lines.append("    </group>")
    else:
        lines += body
    lines += ["</vector>", ""]
    return "\n".join(lines)

def mono_items():
    # Silhouettes with a gap between books, so the pile still reads in one colour.
    return [
        (rrect(29, 64.2, 50, 11.8, 2), "#ffffff", 1),
        (rrect(32, 53.2, 45, 9.8, 2), "#ffffff", 1),
        (rrect(31, 43.2, 42, 9.3, 2), "#ffffff", 1),
        (-5, (54, 38), [(rrect(35, 32.5, 38, 9.4, 2), "#ffffff", 1),
                        ("M56,42.5h3.4v9l-1.7,-1.7l-1.7,1.7z", "#ffffff", 1)]),
    ]

background = """<?xml version="1.0" encoding="utf-8"?>
<!-- Drawn by packaging/icon/draw.py. -->
<vector xmlns:android="http://schemas.android.com/apk/res/android"
    xmlns:aapt="http://schemas.android.com/aapt"
    android:width="108dp" android:height="108dp"
    android:viewportWidth="108" android:viewportHeight="108">
    <path android:pathData="M0,0h108v108h-108z">
        <aapt:attr name="android:fillColor">
            <gradient android:type="linear"
                android:startX="0" android:startY="0" android:endX="108" android:endY="108"
                android:startColor="#FF34558C" android:endColor="#FF1B2C4E" />
        </aapt:attr>
    </path>
</vector>
"""

if __name__ == "__main__":
    root = sys.argv[1]
    res = f"{root}/android/app/src/main/res/drawable"
    files = {
        f"{root}/packaging/linux/nz.tsundoku.Tsundoku.svg": svg(1.3),
        f"{res}/ic_launcher_background.xml": background,
        f"{res}/ic_launcher_foreground.xml": vector(art, "A pile of books waiting to be read."),
        f"{res}/ic_launcher_monochrome.xml": vector(mono_items(), "The pile of books as one silhouette, for themed icons.", mono=True),
        f"{res}/ic_notification.xml": vector(mono_items(), "The pile of books, for notifications.", mono=True, size=24, scale=1.45),
    }
    for path, text in files.items():
        with open(path, "w") as f:
            f.write(text)
        print(path)
